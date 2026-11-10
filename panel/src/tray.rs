//! The tray icon: a StatusNotifierItem on Linux, shown by GNOME's
//! AppIndicator extension and natively by KDE and others, and the menu bar
//! icon on macOS (tray_macos.rs). Both show the menu described here.
#[cfg(not(target_os = "macos"))]
use crossbeam_channel::Sender;
#[cfg(not(target_os = "macos"))]
use ksni::TrayMethods;

/// What the tray icon asks for. Handled by the tray process itself.
#[derive(Clone)]
pub enum Cmd {
    Show,
    Toggle(String),
    StartWeb,
    StopAll,
    OpenUrl(String),
    Quit,
    /// the window started or stopped something: look at the modules now
    Refresh,
    /// the desktop has no tray (no D-Bus session, no StatusNotifier host)
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Unavailable,
}

/// What the tray shows: which modules run, so its menu can offer the opposite.
#[derive(Clone, Default, PartialEq)]
pub struct State {
    pub modules: Vec<(String, String, bool, bool)>, // key, name, running, busy
}

impl State {
    pub fn running_names(&self) -> Vec<&str> {
        self.modules.iter().filter(|(_, _, r, _)| *r).map(|(_, n, _, _)| n.as_str()).collect()
    }

    pub fn tool_tip(&self) -> String {
        let running = self.running_names();
        if running.is_empty() {
            "All modules stopped".into()
        } else {
            format!("Running: {}", running.join(", "))
        }
    }
}

/// One line of the tray menu.
pub enum Entry {
    Item { label: String, enabled: bool, cmd: Cmd },
    Separator,
}

fn item(label: impl Into<String>, cmd: Cmd) -> Entry {
    Entry::Item { label: label.into(), enabled: true, cmd }
}

/// The menu for this state.
pub fn entries(state: &State) -> Vec<Entry> {
    let mut entries = vec![item("Open Control Panel", Cmd::Show), Entry::Separator];
    for (key, name, running, busy) in &state.modules {
        entries.push(Entry::Item {
            label: format!("{} {}", if *running { "Stop" } else { "Start" }, name),
            enabled: !*busy,
            cmd: Cmd::Toggle(key.clone()),
        });
    }
    entries.push(Entry::Separator);
    entries.push(item("Start Apache + MariaDB", Cmd::StartWeb));
    entries.push(item("Stop all", Cmd::StopAll));
    entries.push(Entry::Separator);
    entries.push(item("Open dashboard", Cmd::OpenUrl("http://localhost/".into())));
    entries.push(item("Open phpMyAdmin", Cmd::OpenUrl("http://localhost/phpmyadmin/".into())));
    entries.push(Entry::Separator);
    entries.push(item("Quit", Cmd::Quit));
    entries
}

#[cfg(not(target_os = "macos"))]
pub struct Tray {
    state: State,
    tx: Sender<Cmd>,
}

#[cfg(not(target_os = "macos"))]
fn pixmap(bytes: &[u8]) -> ksni::Icon {
    // ksni wants ARGB32 in network byte order; the file is plain RGBA
    let mut data = Vec::with_capacity(bytes.len());
    for chunk in bytes.as_chunks::<4>().0 {
        data.extend_from_slice(&[chunk[3], chunk[0], chunk[1], chunk[2]]);
    }
    ksni::Icon { width: 64, height: 64, data }
}

#[cfg(not(target_os = "macos"))]
impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "lamppost".into()
    }

    fn title(&self) -> String {
        "LAMPPost".into()
    }

    fn icon_name(&self) -> String {
        "lamppost".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        // used when the icon is not in the icon theme, e.g. from an AppImage;
        // converted once, the host asks for it on every update
        static ON: std::sync::OnceLock<ksni::Icon> = std::sync::OnceLock::new();
        static OFF: std::sync::OnceLock<ksni::Icon> = std::sync::OnceLock::new();
        let icon = if self.state.running_names().is_empty() {
            OFF.get_or_init(|| pixmap(include_bytes!("../../assets/tray-64-off.rgba")))
        } else {
            ON.get_or_init(|| pixmap(include_bytes!("../../assets/tray-64.rgba")))
        };
        vec![icon.clone()]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: "LAMPPost".into(), description: self.state.tool_tip(), ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(Cmd::Show);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        entries(&self.state)
            .into_iter()
            .map(|entry| match entry {
                Entry::Separator => MenuItem::Separator,
                Entry::Item { label, enabled, cmd } => StandardItem {
                    label,
                    enabled,
                    activate: Box::new(move |t: &mut Self| {
                        let _ = t.tx.send(cmd.clone());
                    }),
                    ..Default::default()
                }
                .into(),
            })
            .collect()
    }
}

/// Start the tray on its own thread; returns the channel to update its state.
#[cfg(not(target_os = "macos"))]
pub fn spawn(tx: Sender<Cmd>) -> tokio::sync::mpsc::UnboundedSender<State> {
    let (state_tx, mut state_rx) = tokio::sync::mpsc::unbounded_channel::<State>();
    let failed = tx.clone();
    std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(e) => return eprintln!("lamppost: no tray ({e})"),
            };
            runtime.block_on(async move {
                // at login the tray can start before the desktop's tray host
                // (GNOME's AppIndicator extension) is up: a missing watcher or
                // host is retried for a minute, a missing D-Bus session is not
                const RETRIES: u32 = 30;
                const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
                let mut retries = 0;
                let handle = loop {
                    match (Tray { state: State::default(), tx: tx.clone() }).spawn().await {
                        Ok(handle) => break handle,
                        Err(ksni::Error::Watcher(_) | ksni::Error::WontShow) if retries < RETRIES => {
                            retries += 1;
                            tokio::time::sleep(RETRY_DELAY).await;
                        }
                        Err(e) => {
                            eprintln!("lamppost: tray icon unavailable ({e}) - is the AppIndicator extension enabled?");
                            // without an icon there is nothing to click, so do not
                            // stay behind as a process nobody can reach - but leave
                            // an open window alone, it works without the tray
                            let _ = failed.send(Cmd::Unavailable);
                            return;
                        }
                    }
                };
                while let Some(state) = state_rx.recv().await {
                    handle.update(|tray| tray.state = state.clone()).await;
                }
            });
        })
        .ok();
    state_tx
}
