//! The menu bar icon on macOS: the tray process (`--tray`), without a window
//! and without a Dock icon. AppKit only shows a status item from an event
//! loop on the main thread, so this runs winit's - the library the window
//! uses too - and sleeps in it between looks at the modules.
use crate::TrayLogic;
use crate::tray::{self, Cmd, Entry, State};
use std::time::Instant;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
use winit::window::WindowId;

/// Why the event loop woke up.
enum Wake {
    /// an item of the menu was chosen
    Menu(MenuId),
    /// a command from the window arrived (see serve_tray)
    Command,
}

struct MenuBar {
    logic: TrayLogic,
    commands: crossbeam_channel::Receiver<Cmd>,
    icon: Option<TrayIcon>,
    /// what each item of the current menu asks for
    actions: Vec<(MenuId, Cmd)>,
    /// whether the icon shows "something runs"
    running: Option<bool>,
}

/// A template image: macOS draws only its alpha, in the menu bar's colour.
fn icon(running: bool) -> Option<Icon> {
    let bytes: &[u8] = if running {
        include_bytes!("../../assets/tray-mac-44.rgba")
    } else {
        include_bytes!("../../assets/tray-mac-44-off.rgba")
    };
    Icon::from_rgba(bytes.to_vec(), 44, 44).ok()
}

pub fn run(logic: TrayLogic) {
    let mut builder = EventLoop::<Wake>::with_user_event();
    builder.with_activation_policy(ActivationPolicy::Accessory).with_default_menu(false);
    let event_loop = match builder.build() {
        Ok(event_loop) => event_loop,
        Err(e) => return eprintln!("lamppost: no menu bar icon ({e})"),
    };
    let (tx, rx) = crossbeam_channel::unbounded::<Cmd>();
    let proxy = event_loop.create_proxy();
    crate::serve_tray(tx, move || {
        let _ = proxy.send_event(Wake::Command);
    });
    let proxy = std::sync::Mutex::new(event_loop.create_proxy());
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if let Ok(proxy) = proxy.lock() {
            let _ = proxy.send_event(Wake::Menu(event.id));
        }
    }));
    let mut bar = MenuBar { logic, commands: rx, icon: None, actions: Vec::new(), running: None };
    if let Err(e) = event_loop.run_app(&mut bar) {
        eprintln!("lamppost: the menu bar icon ended ({e})");
    }
}

impl MenuBar {
    fn create(&mut self, event_loop: &ActiveEventLoop) {
        let mut builder = TrayIconBuilder::new().with_tooltip("LAMPPost").with_menu_on_left_click(true);
        if let Some(image) = icon(false) {
            builder = builder.with_icon_templated(image);
        }
        match builder.build() {
            Ok(tray) => self.icon = Some(tray),
            Err(e) => {
                // nothing to click: do not stay behind as a process nobody can reach
                eprintln!("lamppost: menu bar icon unavailable ({e})");
                event_loop.exit();
            }
        }
    }

    fn show(&mut self, state: &State) {
        let Some(tray) = &self.icon else { return };
        let running = !state.running_names().is_empty();
        if self.running != Some(running) {
            let _ = tray.set_icon_templated(icon(running));
            self.running = Some(running);
        }
        let _ = tray.set_tooltip(Some(format!("LAMPPost - {}", state.tool_tip())));
        let menu = Menu::new();
        self.actions.clear();
        for entry in tray::entries(state) {
            match entry {
                Entry::Separator => {
                    let _ = menu.append(&PredefinedMenuItem::separator());
                }
                Entry::Item { label, enabled, cmd } => {
                    let item = MenuItem::new(label, enabled, None);
                    self.actions.push((item.id().clone(), cmd));
                    let _ = menu.append(&item);
                }
            }
        }
        tray.set_menu(Some(Box::new(menu)));
    }

    fn handle(&mut self, event_loop: &ActiveEventLoop, cmd: Cmd) {
        if !self.logic.handle(cmd) {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler<Wake> for MenuBar {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        // AppKit accepts the status item once the loop has started
        if matches!(cause, StartCause::Init) {
            self.create(event_loop);
        }
    }

    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, wake: Wake) {
        if let Wake::Menu(id) = wake
            && let Some(cmd) = self.actions.iter().find(|(item, _)| *item == id).map(|(_, cmd)| cmd.clone())
        {
            self.handle(event_loop, cmd);
        }
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _window: WindowId, _event: WindowEvent) {}

    /// After every wake-up: commands from the window, then the modules, then
    /// sleep until the next look (or the next click).
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        while let Ok(cmd) = self.commands.try_recv() {
            self.handle(event_loop, cmd);
        }
        if event_loop.exiting() {
            return;
        }
        if let Some(state) = self.logic.poll() {
            self.show(&state);
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + self.logic.wait()));
    }
}
