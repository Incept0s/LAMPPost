//! The Databases tab (lamppost-db addon): numbers, the instance table, the
//! New-database dialog and the trash confirmation.
//!
//! State comes from the instance folders (see databases.rs); every action is
//! a "lamppost db ..." run in the background, like the modules' start/stop.
use super::{App, Dialog, Msg};
use crate::addons::Addon;
use crate::databases::{self, EngineInfo, Instance, Kind};
use crate::settings::Look;
use crate::widgets::{card, cell, error_box, filled_button, heading, muted, note_box, plain_button, section, segmented, switch, tag, tile};
use crate::{addons, cli, theme};
use eframe::egui::{self, Align, FontId, Layout, RichText, Vec2};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Space the log keeps under the table: a share of the height, so a small
/// window still shows a few rows of both
const LOG_SHARE: f32 = 0.4;
const LOG_MIN: f32 = 135.0;
const LOG_MAX: f32 = 180.0;
/// LAMPPost's own ports, which lamppost-db never hands out
const RESERVED_PORTS: [u16; 7] = [21, 25, 80, 443, 3306, 8005, 8080];

// column widths of the table; the name takes what is left
const GAP: f32 = 6.0;
const W_DOT: f32 = 14.0;
const W_STATUS: f32 = 64.0;
const W_TYPE: f32 = 70.0;
const W_PORT: f32 = 68.0;
const W_SIZE: f32 = 58.0;
const W_BACKUP: f32 = 84.0;
const W_AUTO: f32 = 38.0;
const W_START: f32 = 84.0;
const W_ADMIN: f32 = 66.0;
const W_SHELL: f32 = 56.0;
const W_MENU: f32 = 30.0;
/// below this the Size and Last backup columns move into the name's tooltip
const MIN_NAME: f32 = 130.0;

pub(super) struct DbState {
    pub addon: Addon,
    pub instances: Vec<Instance>,
    sizes: HashMap<String, u64>,
    /// 0 = all engines, otherwise index into databases::ENGINES + 1
    filter: usize,
    new: NewDb,
    /// the instance waiting for "Move to trash" to be confirmed
    trash: String,
    restore: Restore,
    /// the port button that was just clicked, for its "Copied" feedback
    copied: Option<(String, Instant)>,
    sizer: Option<crossbeam_channel::Sender<()>>,
    /// folders of the instances whose container runs, from the watcher
    containers: HashSet<String>,
    watcher: Option<crossbeam_channel::Sender<()>>,
    autostarted: bool,
}

/// "Restore a backup": the instance's backups, newest first.
#[derive(Default)]
struct Restore {
    name: String,
    /// (file, size, when as text, made by a restore before it ran)
    backups: Vec<(std::path::PathBuf, u64, String, bool)>,
    selected: usize,
    restoring: bool,
    error: String,
}

#[derive(Default)]
struct NewDb {
    name: String,
    engine: usize,
    port: String,
    engines: Vec<EngineInfo>,
    autostart: bool,
    loading: bool,
    creating: bool,
    error: String,
    /// put the cursor into the name field once the dialog is open
    focus: bool,
}

impl DbState {
    pub fn new() -> DbState {
        DbState {
            addon: addons::state("db"),
            instances: Vec::new(),
            sizes: HashMap::new(),
            filter: 0,
            new: NewDb::default(),
            trash: String::new(),
            restore: Restore::default(),
            copied: None,
            sizer: None,
            containers: HashSet::new(),
            watcher: None,
            autostarted: false,
        }
    }

    /// Both background threads look again now (after a long battery wait).
    pub fn poke_threads(&self) {
        self.poke_sizer();
        self.poke_watcher();
    }

    fn poke_sizer(&self) {
        if let Some(sizer) = &self.sizer {
            let _ = sizer.send(());
        }
    }

    fn poke_watcher(&self) {
        if let Some(watcher) = &self.watcher {
            let _ = watcher.send(());
        }
    }
}

enum RowAction {
    Toggle(String),
    Admin(String),
    Shell(String),
    Copy(String, String),
    Autostart(String, bool),
    Backup(String),
    Logs(String),
    Folder(String),
    Trash(String),
    Restore(String),
}

impl App {
    // ------------------------------------------------------------- state
    /// Called with the module poll: looks at the addon and the instance
    /// folders (files only, no programs).
    pub(super) fn refresh_databases(&mut self) {
        self.db.addon = addons::state("db");
        if self.db.addon != Addon::Ready {
            self.db.instances.clear();
            return;
        }
        if self.db.sizer.is_none() {
            let (poke, wait) = crossbeam_channel::unbounded();
            let tx = self.tx.clone();
            databases::spawn_sizer(wait, move |sizes| {
                let _ = tx.send(Msg::DbSizes(sizes));
                crate::wake_ui();
            });
            self.db.sizer = Some(poke);
            let (poke, wait) = crossbeam_channel::unbounded();
            let tx = self.tx.clone();
            databases::spawn_container_watch(wait, move |running| {
                let _ = tx.send(Msg::DbContainers(running));
                crate::wake_ui();
            });
            self.db.watcher = Some(poke);
        }
        let before: Vec<(String, bool)> = self.db.instances.iter().map(|i| (i.name.clone(), i.running())).collect();
        databases::refresh(&mut self.db.instances, &self.db.containers);
        let changes: Vec<(String, bool, String)> = self
            .db
            .instances
            .iter()
            .filter(|i| i.kind != Kind::File)
            .filter(|i| before.iter().any(|(name, was)| *name == i.name && *was != i.running()))
            .map(|i| {
                let how = match i.pid {
                    Some(pid) => format!("PID {pid}"),
                    None => format!("container lamppost-{}", i.name),
                };
                (i.name.clone(), i.running(), how)
            })
            .collect();
        for (name, running, how) in changes {
            if running {
                self.log(&name, format!("Running ({how})"));
            } else {
                self.log(&name, "Stopped");
            }
        }
        if !self.db.autostarted {
            self.db.autostarted = true;
            let names: Vec<String> = self
                .db
                .instances
                .iter()
                .filter(|i| i.autostart && i.kind != Kind::File && !i.running())
                .map(|i| i.name.clone())
                .collect();
            if !names.is_empty() {
                self.log("databases", format!("Autostart: {}", names.join(", ")));
                self.db_run("start", names);
            }
        }
    }

    /// "lamppost db <verb> <names...>" in the background. The instances it
    /// works on show as busy until it finishes.
    fn db_run(&mut self, verb: &'static str, names: Vec<String>) {
        let label = match verb {
            "start" => Some("Starting"),
            "stop" => Some("Stopping"),
            "backup" => Some("Backing up"),
            "restore" => Some("Restoring"),
            "remove" => Some("Removing"),
            _ => None,
        };
        if let Some(label) = label {
            // no names: lamppost db start/stop works on every instance
            let all = names.is_empty();
            for instance in &mut self.db.instances {
                let targeted = if all { instance.kind != Kind::File } else { names.contains(&instance.name) };
                if targeted {
                    instance.busy = Some(label);
                }
            }
            let target = if all { "all instances".to_string() } else { names.join(", ") };
            self.log(if names.len() == 1 { &names[0] } else { "databases" }, format!("{label} {target} ..."));
        }
        let mut args = vec!["db".to_string(), verb.to_string()];
        args.extend(names);
        self.poll_faster();
        let tx = self.tx.clone();
        cli::run_lamppost(args.clone(), move |code, output| {
            let _ = tx.send(Msg::Db { args, code, output });
            crate::wake_ui();
        });
    }

    pub(super) fn db_finished(&mut self, args: Vec<String>, code: i32, output: String) {
        let verb = args.get(1).map(String::as_str).unwrap_or("");
        // the instance names follow the verb, before any --option
        let names: Vec<String> = args
            .iter()
            .skip(2)
            .take_while(|a| !a.starts_with("--"))
            .filter(|a| databases::valid_name(a))
            .cloned()
            .collect();
        let source = if names.len() == 1 { names[0].clone() } else { "databases".to_string() };
        match verb {
            "engines" => {
                self.db.new.loading = false;
                if code == 0 {
                    self.db.new.engines = databases::parse_engines(&output);
                    // preselect the first engine that is installed
                    self.db.new.engine = self.db.new.engines.iter().position(|e| e.installed).unwrap_or(0);
                    self.db.new.port = self.selected_engine().and_then(|e| e.next_port).map(|p| p.to_string()).unwrap_or_default();
                } else {
                    self.db.new.error = output.trim().to_string();
                }
                return;
            }
            "create" => {
                self.db.new.creating = false;
                if code == 0 {
                    if self.dialog == Dialog::NewDatabase {
                        self.dialog = Dialog::None;
                    }
                    self.db.filter = 0;
                } else {
                    self.db.new.error = output.trim().to_string();
                }
            }
            "restore" => {
                self.db.restore.restoring = false;
                if code == 0 {
                    if self.dialog == Dialog::RestoreDatabase {
                        self.dialog = Dialog::None;
                    }
                } else {
                    self.db.restore.error = output.trim().to_string();
                }
            }
            "admin" if code == 0 => {
                if let Some(url) = output.lines().map(str::trim).find(|l| l.starts_with("http")) {
                    self.log(&source, format!("Opening {url}"));
                    if !cli::open_url(url) {
                        self.error(&source, format!("Could not open it - is {} installed?", crate::cli::OPENER));
                    }
                }
                return;
            }
            _ => {}
        }
        for raw in output.lines() {
            // lamppost-db prefixes its error messages with "lamppost db:"
            let bad = raw.starts_with("lamppost db:") || raw.to_lowercase().contains("failed");
            let line = raw.trim().trim_start_matches("lamppost db:").trim();
            // "Start it with: lamppost db start ..." is advice for the terminal
            if line.is_empty() || line.ends_with("...") || line.contains("already running") || line.starts_with("Start it with") {
                continue;
            }
            self.push_log(&source, line.to_string(), bad);
        }
        if code != 0 && verb != "admin" {
            self.error(&source, format!("{verb} failed (exit code {code})"));
        }
        for instance in &mut self.db.instances {
            if names.is_empty() || names.contains(&instance.name) {
                instance.busy = None;
            }
        }
        if matches!(verb, "create" | "backup" | "restore" | "remove") {
            self.db.poke_sizer();
        }
        if matches!(verb, "start" | "stop" | "backup" | "remove") {
            self.db.poke_watcher();
        }
        self.poll_faster();
    }

    pub(super) fn db_sizes(&mut self, sizes: HashMap<String, u64>) {
        self.db.sizes = sizes;
    }

    pub(super) fn db_containers(&mut self, running: HashSet<String>) {
        self.db.containers = running;
        self.refresh_databases();
    }

    fn open_new_database(&mut self) {
        self.db.new = NewDb { loading: true, focus: true, ..NewDb::default() };
        self.dialog = Dialog::NewDatabase;
        self.db_run("engines", Vec::new());
    }

    fn selected_engine(&self) -> Option<&EngineInfo> {
        self.db.new.engines.get(self.db.new.engine)
    }

    // --------------------------------------------------------------- the tab
    pub(super) fn databases_tab(&mut self, ui: &mut egui::Ui) {
        let (p, look) = (self.palette, self.look);

        // the numbers
        let servers = self.db.instances.iter().filter(|i| i.kind != Kind::File).count();
        let running = self.db.instances.iter().filter(|i| i.running()).count();
        let never = self.db.instances.iter().filter(|i| i.last_backup.is_empty()).count();
        let disk = if self.db.sizes.is_empty() && !self.db.instances.is_empty() {
            "…".to_string()
        } else {
            databases::human_size(self.db.instances.iter().filter_map(|i| self.db.sizes.get(&i.name)).sum())
        };
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 3.0 * 10.0) / 4.0;
            tile(ui, &p, look, width, "INSTANCES", &self.db.instances.len().to_string(), false);
            tile(ui, &p, look, width, "RUNNING", &format!("{running} of {servers}"), false);
            tile(ui, &p, look, width, "DISK USED", &disk, false);
            tile(ui, &p, look, width, "NEVER BACKED UP", &never.to_string(), never > 0);
        });

        // engine filter and the actions for all of them
        let mut options: Vec<(usize, String)> = vec![(0, format!("All  {}", self.db.instances.len()))];
        for (index, engine) in databases::ENGINES.iter().enumerate() {
            let count = self.db.instances.iter().filter(|i| i.engine == engine.key).count();
            if count > 0 {
                options.push((index + 1, format!("{}  {count}", engine.label)));
            }
        }
        if !options.iter().any(|(i, _)| *i == self.db.filter) {
            self.db.filter = 0;
        }
        let options: Vec<(usize, &str)> = options.iter().map(|(i, l)| (*i, l.as_str())).collect();
        let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
        // the filter and the three buttons share a line when they fit
        let buttons = 120.0 + 2.0 * 86.0 + 3.0 * 10.0;
        let one_line = crate::widgets::segmented_width(ui, &labels) + buttons + 20.0 <= ui.available_width();
        let mut filter = self.db.filter;
        let mut new = false;
        let mut start_all = false;
        let mut stop_all = false;
        let stopped = self.db.instances.iter().any(|i| i.kind != Kind::File && !i.running() && i.busy.is_none());
        let started = self.db.instances.iter().any(|i| i.running() && i.busy.is_none());
        let mut actions = |ui: &mut egui::Ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                new = filled_button(ui, &p, look, "New database", p.accent_btn, 120.0).clicked();
                stop_all = ui.add_enabled(started, egui::Button::new("Stop all").min_size(Vec2::new(86.0, 30.0))).clicked();
                start_all =
                    ui.add_enabled(stopped, egui::Button::new("Start all").min_size(Vec2::new(86.0, 30.0))).clicked();
            });
        };
        // the filter only means something once there are instances
        let show_filter = !self.db.instances.is_empty();
        if one_line {
            ui.horizontal(|ui| {
                if show_filter {
                    segmented(ui, &p, &mut filter, &options, true);
                }
                actions(ui);
            });
        } else {
            ui.horizontal(|ui| {
                if show_filter {
                    segmented(ui, &p, &mut filter, &options, true);
                }
            });
            ui.horizontal(|ui| actions(ui));
        }
        self.db.filter = filter;
        if new {
            self.open_new_database();
        }
        if start_all {
            self.db_run("start", Vec::new());
        }
        if stop_all {
            self.db_run("stop", Vec::new());
        }

        // the table
        let log = (ui.available_height() * LOG_SHARE).clamp(LOG_MIN, LOG_MAX);
        let height = (ui.available_height() - log).max(120.0);
        let mut actions: Vec<RowAction> = Vec::new();
        card(ui, &p, look, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(height - 28.0);
            if self.db.instances.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("No databases yet").font(FontId::new(16.0, theme::bold())).color(p.text));
                    ui.add_space(4.0);
                    muted(ui, &p, "Create one with New database, or on the command line:");
                    ui.label(
                        RichText::new("lamppost db create shop --engine postgresql")
                            .font(FontId::monospace(12.5))
                            .color(p.text),
                    );
                });
                return;
            }
            // one width for every row: the scroll bar keeps its space
            let width = ui.available_width() - 12.0;
            let compact = width - self.fixed_width(false) < MIN_NAME;
            let name_width = (width - self.fixed_width(compact)).max(90.0);
            self.table_header(ui, compact, name_width);
            let rows_height = ui.available_height();
            egui::ScrollArea::vertical()
                .id_salt("database-rows")
                .max_height(rows_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                // the rows carry their own padding
                ui.spacing_mut().item_spacing.y = 0.0;
                let filter = self.db.filter.checked_sub(1).and_then(|i| databases::ENGINES.get(i)).map(|e| e.key);
                let visible: Vec<usize> = (0..self.db.instances.len())
                    .filter(|&i| filter.is_none_or(|key| self.db.instances[i].engine == key))
                    .collect();
                for (row, &index) in visible.iter().enumerate() {
                    if row > 0 {
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 0.0, p.border);
                    }
                    self.table_row(ui, index, compact, name_width, &mut actions);
                }
            });
        });
        let ctx = ui.ctx().clone();
        for action in actions {
            self.row_action(&ctx, action);
        }
    }

    fn fixed_width(&self, compact: bool) -> f32 {
        let columns = [W_DOT, W_STATUS, W_PORT, W_AUTO, W_START, W_ADMIN, W_SHELL, W_MENU];
        // compact: type, size and last backup live in the name's tooltip
        let extra = if compact { 0.0 } else { W_TYPE + W_SIZE + W_BACKUP + 3.0 * GAP };
        columns.iter().sum::<f32>() + columns.len() as f32 * GAP + extra
    }

    fn table_header(&self, ui: &mut egui::Ui, compact: bool, name_width: f32) {
        let p = self.palette;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            let head = |ui: &mut egui::Ui, width: f32, text: &str| {
                cell(ui, width, false, |ui| {
                    ui.label(RichText::new(text).font(FontId::new(11.0, theme::semibold())).color(p.muted));
                });
            };
            head(ui, W_DOT, "");
            head(ui, name_width, "NAME");
            head(ui, W_STATUS, "STATUS");
            if !compact {
                head(ui, W_TYPE, "TYPE");
            }
            head(ui, W_PORT, "PORT");
            if !compact {
                head(ui, W_SIZE, "SIZE");
                head(ui, W_BACKUP, "LAST BACKUP");
            }
            head(ui, W_AUTO, "AUTO");
        });
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().rect_filled(line, 0.0, p.border);
    }

    fn table_row(&self, ui: &mut egui::Ui, index: usize, compact: bool, name_width: f32, actions: &mut Vec<RowAction>) {
        let (p, look) = (self.palette, self.look);
        let instance = &self.db.instances[index];
        let name = instance.name.clone();
        let file = instance.kind == Kind::File;
        let running = instance.running();
        let busy = instance.busy;
        let size = self.db.sizes.get(&name).map(|s| databases::human_size(*s)).unwrap_or_else(|| "…".into());
        let backup = databases::when(&instance.last_backup);
        let conn = instance.conn_string();

        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 46.0), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            crate::widgets::dot(ui, &p, running, busy.is_some());

            // name, and engine + version under it
            let (rect, response) = ui.allocate_exact_size(Vec2::new(name_width, 40.0), egui::Sense::hover());
            let mut text_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)));
            text_ui.spacing_mut().item_spacing.y = 1.0;
            text_ui.add(egui::Label::new(RichText::new(&name).font(FontId::new(14.5, theme::bold())).color(p.text)).truncate());
            let engine = format!("{} {}", instance.label(), instance.version);
            text_ui.add(egui::Label::new(RichText::new(&engine).size(11.5).color(p.muted)).truncate());
            let mut tip = format!("{engine}\n{}", instance.dir.display());
            if compact {
                tip += &format!(
                    "\nType: {}\nSize: {size}\nLast backup: {}",
                    instance.kind.label(),
                    backup.clone().unwrap_or_else(|| "never".into())
                );
            }
            response.on_hover_text(tip);

            let (status, colour) = match (busy, instance.state()) {
                (Some(label), _) => (format!("{}…", label.to_lowercase()), p.accent),
                (None, "running") => ("running".into(), p.green),
                (None, "ready") => ("ready".into(), p.blue),
                (None, other) => (other.into(), p.muted),
            };
            cell(ui, W_STATUS, false, |ui| {
                ui.label(RichText::new(status).font(FontId::new(12.5, theme::semibold())).color(colour));
            });
            if !compact {
                cell(ui, W_TYPE, false, |ui| {
                    tag(ui, instance.kind.label(), p.muted, p.card_alt);
                });
            }

            // the port copies the connection string
            let copied = self.db.copied.as_ref().is_some_and(|(n, at)| *n == name && at.elapsed() < Duration::from_millis(1500));
            let label = if copied {
                "Copied".to_string()
            } else {
                instance.port.map(|p| format!(":{p}")).unwrap_or_else(|| "path".into())
            };
            let port = ui
                .add_sized(
                    [W_PORT, 26.0],
                    egui::Button::new(RichText::new(label).font(FontId::monospace(12.0)).color(if copied { p.green } else { p.text })),
                )
                .on_hover_text(format!("Copy the connection string\n{conn}"));
            if port.clicked() {
                actions.push(RowAction::Copy(name.clone(), conn.clone()));
            }

            if !compact {
                cell(ui, W_SIZE, false, |ui| {
                    ui.label(RichText::new(&size).size(12.5).color(p.text));
                });
                cell(ui, W_BACKUP, false, |ui| match &backup {
                    Some(when) => {
                        ui.label(RichText::new(when).size(12.5).color(p.text));
                    }
                    None => {
                        tag(ui, "never", p.red, p.red_soft);
                    }
                });
            }

            let mut autostart = instance.autostart;
            cell(ui, W_AUTO, false, |ui| {
                ui.add_enabled_ui(!file, |ui| {
                    let tip = if file { "SQLite has no server to start" } else { "Start with the control panel" };
                    if switch(ui, &p, look, &mut autostart).on_hover_text(tip).changed() {
                        actions.push(RowAction::Autostart(name.clone(), autostart));
                    }
                });
            });

            if file {
                ui.add_enabled_ui(false, |ui| ui.add_sized([W_START, 30.0], egui::Button::new("No server")))
                    .inner
                    .on_disabled_hover_text("SQLite is a file; programs open it directly");
            } else {
                let (label, fill) = if running { ("Stop", p.red_btn) } else { ("Start", p.green_btn) };
                let radius = if look == Look::Classic { 3 } else { 10 };
                let button = egui::Button::new(RichText::new(label).font(FontId::new(13.5, theme::semibold())).color(p.on_color))
                    .fill(fill)
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(egui::CornerRadius::same(radius));
                if ui.add_sized([W_START, 30.0], button).clicked() && busy.is_none() {
                    actions.push(RowAction::Toggle(name.clone()));
                }
            }
            let usable = file || running;
            let why = "Start the database first";
            if ui.add_enabled_ui(usable, |ui| ui.add_sized([W_ADMIN, 30.0], egui::Button::new("Admin"))).inner
                .on_disabled_hover_text(why)
                .clicked()
            {
                actions.push(RowAction::Admin(name.clone()));
            }
            if ui.add_enabled_ui(usable, |ui| ui.add_sized([W_SHELL, 30.0], egui::Button::new("Shell"))).inner
                .on_disabled_hover_text(why)
                .clicked()
            {
                actions.push(RowAction::Shell(name.clone()));
            }
            // three dots, drawn: the fonts have no "⋯"
            let menu = ui.add_sized([W_MENU, 30.0], egui::Button::new("")).on_hover_text("More");
            for dx in [-5.0, 0.0, 5.0] {
                ui.painter().circle_filled(menu.rect.center() + Vec2::new(dx, 0.0), 1.6, p.text);
            }
            let has_log = instance.log_file().is_some();
            egui::Popup::menu(&menu).show(|ui| {
                ui.set_min_width(180.0);
                if ui.add_enabled(busy.is_none(), egui::Button::new("Back up now")).clicked() {
                    actions.push(RowAction::Backup(name.clone()));
                    ui.close();
                }
                if ui.add_enabled(busy.is_none(), egui::Button::new("Restore a backup…")).clicked() {
                    actions.push(RowAction::Restore(name.clone()));
                    ui.close();
                }
                if ui.add_enabled(has_log, egui::Button::new("Open logs")).clicked() {
                    actions.push(RowAction::Logs(name.clone()));
                    ui.close();
                }
                if ui.button("Open folder").clicked() {
                    actions.push(RowAction::Folder(name.clone()));
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(busy.is_none(), egui::Button::new(RichText::new("Move to trash…").color(p.red)))
                    .clicked()
                {
                    actions.push(RowAction::Trash(name.clone()));
                    ui.close();
                }
            });
        });
    }

    fn row_action(&mut self, ctx: &egui::Context, action: RowAction) {
        match action {
            RowAction::Toggle(name) => {
                let running = self.db.instances.iter().any(|i| i.name == name && i.running());
                self.db_run(if running { "stop" } else { "start" }, vec![name]);
            }
            RowAction::Admin(name) => {
                // engines without a web admin (MongoDB): their shell instead
                let terminal = self
                    .db
                    .instances
                    .iter()
                    .find(|i| i.name == name)
                    .and_then(|i| databases::engine(&i.engine))
                    .is_some_and(|e| e.terminal_admin);
                if terminal {
                    self.row_action(ctx, RowAction::Shell(name));
                } else {
                    self.db_run("admin", vec![name]);
                }
            }
            RowAction::Shell(name) => {
                let lamppost = crate::settings::path("lamppost").display().to_string();
                let command = [lamppost, "db".into(), "shell".into(), name.clone()];
                if cli::open_terminal_running(&command) {
                    self.log(&name, "Opening a shell");
                } else {
                    self.error(&name, "No terminal program found");
                }
            }
            RowAction::Copy(name, conn) => {
                ctx.copy_text(conn.clone());
                self.log(&name, format!("Copied: {conn}"));
                self.db.copied = Some((name, Instant::now()));
                ctx.request_repaint_after(Duration::from_millis(1600));
            }
            RowAction::Autostart(name, on) => {
                if let Some(instance) = self.db.instances.iter_mut().find(|i| i.name == name) {
                    match instance.set_autostart(on) {
                        Ok(()) => self.log(&name, format!("Autostart {}", if on { "on" } else { "off" })),
                        Err(e) => self.error(&name, format!("Could not write instance.ini: {e}")),
                    }
                }
            }
            RowAction::Backup(name) => self.db_run("backup", vec![name]),
            RowAction::Logs(name) => {
                if let Some(file) = self.db.instances.iter().find(|i| i.name == name).and_then(Instance::log_file) {
                    self.open_log_viewer(Some(&file));
                }
            }
            RowAction::Folder(name) => {
                if let Some(instance) = self.db.instances.iter().find(|i| i.name == name) {
                    cli::open_path(&instance.dir);
                }
            }
            RowAction::Restore(name) => {
                let backups = self
                    .db
                    .instances
                    .iter()
                    .find(|i| i.name == name)
                    .map(|i| list_backups(&i.dir.join("backups")))
                    .unwrap_or_default();
                // preselect the newest real backup, not a copy a restore made
                let selected = backups.iter().position(|b| !b.3).unwrap_or(0);
                self.db.restore = Restore { name, backups, selected, ..Restore::default() };
                self.dialog = Dialog::RestoreDatabase;
            }
            RowAction::Trash(name) => {
                self.db.trash = name;
                self.dialog = Dialog::TrashDatabase;
            }
        }
    }

    // ------------------------------------------------------------ dialogs
    pub(super) fn new_database_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "new-database", 560.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            heading(ui, &p, "New database");
            muted(ui, &p, "A new instance with its own folder, data and port. It runs as your user on 127.0.0.1.");
            ui.spacing_mut().item_spacing.y = 6.0;

            section(ui, &p, "NAME");
            let edit = ui.add(
                egui::TextEdit::singleline(&mut app.db.new.name)
                    .hint_text("for example shop")
                    .desired_width(f32::INFINITY),
            );
            if app.db.new.focus {
                edit.request_focus();
                app.db.new.focus = false;
            }
            if edit.changed() {
                app.db.new.name = app.db.new.name.to_lowercase().replace(' ', "-");
                app.db.new.error.clear();
            }
            let name = app.db.new.name.clone();
            let exists = databases::root().join(&name).exists();
            let name_problem = if name.is_empty() {
                None
            } else if !databases::valid_name(&name) {
                Some("2-31 characters: a-z, 0-9 and \"-\", starting with a letter")
            } else if exists {
                Some("An instance with this name already exists")
            } else {
                None
            };
            match name_problem {
                Some(problem) => {
                    ui.label(RichText::new(problem).size(12.0).color(p.red));
                }
                None => muted(ui, &p, &format!("Folder: {}", databases::root().join(if name.is_empty() { "<name>" } else { &name }).display())),
            }

            section(ui, &p, "ENGINE");
            if app.db.new.loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    muted(ui, &p, "Looking for installed engines…");
                });
            } else if app.db.new.engines.is_empty() {
                ui.label(RichText::new("lamppost-db reported no engines").color(p.red));
            } else {
                let labels: Vec<(usize, String)> =
                    app.db.new.engines.iter().enumerate().map(|(i, e)| (i, e.label.clone())).collect();
                let options: Vec<(usize, &str)> = labels.iter().map(|(i, l)| (*i, l.as_str())).collect();
                if segmented(ui, &p, &mut app.db.new.engine, &options, !app.db.new.creating) {
                    app.db.new.port =
                        app.selected_engine().and_then(|e| e.next_port).map(|p| p.to_string()).unwrap_or_default();
                    app.db.new.error.clear();
                }
                if let Some(engine) = app.selected_engine().cloned() {
                    if engine.kind == Kind::Container {
                        note_box(
                            ui,
                            &p,
                            look,
                            &format!(
                                "{} LAMPPost otherwise uses only your distribution's packages. The image is \
                                 downloaded when you create the first {} instance.",
                                engine.note, engine.label
                            ),
                        );
                    }
                    if engine.installed {
                        let how = match engine.kind {
                            Kind::Native => "runs as your user from your distribution's package",
                            Kind::File => "a single file, no server",
                            Kind::Container => "runs in a rootless Podman container",
                        };
                        muted(ui, &p, &format!("{} {} - {how}", engine.label, engine.version));
                    } else {
                        ui.label(RichText::new(format!("{} is not installed. {}", engine.label, engine.install)).size(12.0).color(p.red));
                    }
                }
            }

            let engine = app.selected_engine().cloned();
            let file = engine.as_ref().is_some_and(|e| e.kind == Kind::File);
            let mut port_problem: Option<String> = None;
            if !file {
                section(ui, &p, "PORT");
                ui.horizontal(|ui| {
                    ui.add_enabled(
                        !app.db.new.loading,
                        egui::TextEdit::singleline(&mut app.db.new.port).desired_width(90.0).font(FontId::monospace(13.0)),
                    );
                    if let Some(next) = engine.as_ref().and_then(|e| e.next_port) {
                        muted(ui, &p, &format!("next free port: {next}"));
                    }
                });
                port_problem = app.new_port_problem(&app.db.new.port);
                if let Some(problem) = &port_problem {
                    ui.label(RichText::new(problem).size(12.0).color(p.red));
                }
            }

            section(ui, &p, "OPTIONS");
            ui.add_enabled_ui(!file, |ui| {
                crate::widgets::square_ticks(ui);
                ui.checkbox(&mut app.db.new.autostart, "Start it whenever the control panel opens");
            });

            section(ui, &p, "CONNECTION");
            let port = app.db.new.port.parse().ok();
            let preview = match &engine {
                Some(e) if !name.is_empty() => databases::conn_string(&e.key, &name, port),
                _ => "-".into(),
            };
            ui.label(RichText::new(preview).font(FontId::monospace(12.5)).color(p.text));

            error_box(ui, &p, look, &app.db.new.error);

            ui.add_space(12.0);
            let ready = databases::valid_name(&name)
                && !exists
                && engine.as_ref().is_some_and(|e| e.installed)
                && port_problem.is_none()
                && !app.db.new.creating;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if app.db.new.creating { "Creating…" } else { "Create" };
                let fill = if ready { p.accent_btn } else { p.faint };
                if filled_button(ui, &p, look, label, fill, 110.0).clicked()
                    && ready
                    && let Some(engine) = &engine
                {
                    app.create_database(engine);
                }
                if plain_button(ui, "Cancel", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
                if app.db.new.creating {
                    ui.spinner();
                }
            });
        });
    }

    /// Why a port typed into the New dialog cannot be used (lamppost-db
    /// checks again, including whether another program listens there).
    fn new_port_problem(&self, text: &str) -> Option<String> {
        let Ok(port) = text.trim().parse::<u16>() else {
            return Some("Enter a port number between 1 and 65535".into());
        };
        if port == 0 {
            return Some("Enter a port number between 1 and 65535".into());
        }
        if RESERVED_PORTS.contains(&port) {
            return Some(format!("{port} belongs to one of LAMPPost's own modules"));
        }
        // databases and apps share the ports
        let owner = self.db.instances.iter().find(|i| i.port == Some(port)).map(|i| i.name.clone()).or_else(|| {
            self.apps.apps.iter().find(|a| a.port == Some(port)).map(|a| format!("the app {}", a.name))
        });
        owner.map(|owner| format!("{port} is already assigned to {owner}"))
    }

    fn create_database(&mut self, engine: &EngineInfo) {
        let new = &mut self.db.new;
        new.creating = true;
        new.error.clear();
        let mut args = vec!["create".to_string(), new.name.clone(), "--engine".into(), engine.key.clone()];
        let port = new.port.trim().to_string();
        // only pass a port the user chose; otherwise lamppost-db picks it
        if engine.kind != Kind::File && Some(port.clone()) != engine.next_port.map(|p| p.to_string()) {
            args.extend(["--port".to_string(), port]);
        }
        if new.autostart && engine.kind != Kind::File {
            args.push("--autostart".into());
        }
        let mut full = vec!["db".to_string()];
        full.extend(args);
        let tx = self.tx.clone();
        cli::run_lamppost(full.clone(), move |code, output| {
            let _ = tx.send(Msg::Db { args: full, code, output });
            crate::wake_ui();
        });
    }

    pub(super) fn restore_database_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "restore-database", 560.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            let name = app.db.restore.name.clone();
            heading(ui, &p, &format!("Restore {name}"));
            muted(ui, &p, "Replaces its data with a backup. The current state is backed up first, so this can be undone.");
            ui.spacing_mut().item_spacing.y = 0.0;
            section(ui, &p, "BACKUPS");
            if app.db.restore.backups.is_empty() {
                ui.add_space(8.0);
                muted(ui, &p, "No backups yet. Make one with Back up now in the same menu.");
            }
            let busy = app.db.restore.restoring;
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for index in 0..app.db.restore.backups.len() {
                    let (file, size, when, before) = app.db.restore.backups[index].clone();
                    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), egui::Sense::hover());
                    let selected = app.db.restore.selected == index;
                    if selected {
                        ui.painter().rect_filled(row, egui::CornerRadius::same(6), p.accent_soft);
                    } else if ui.rect_contains_pointer(row) && !busy {
                        ui.painter().rect_filled(row, egui::CornerRadius::same(6), p.hover_fill());
                    } else if index % 2 == 1 {
                        ui.painter().rect_filled(row, egui::CornerRadius::same(6), p.card_alt);
                    }
                    let mut line = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(row.shrink2(Vec2::new(10.0, 0.0)))
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    line.spacing_mut().item_spacing.x = 8.0;
                    let file_name = file.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                    cell(&mut line, 150.0, false, |ui| {
                        ui.label(RichText::new(&when).color(if selected { p.accent } else { p.text }));
                    });
                    cell(&mut line, 70.0, true, |ui| {
                        ui.label(RichText::new(databases::human_size(size)).size(12.5).color(p.muted));
                    });
                    // the tag on the right first; the file name takes the rest
                    line.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if before {
                            tag(ui, "before a restore", p.muted, p.card_alt);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(&file_name).font(FontId::monospace(11.5)).color(p.muted))
                                    .truncate()
                                    .sense(egui::Sense::empty()),
                            );
                        });
                    });
                    // the click area goes on top of the row's contents, so a
                    // click anywhere on the row selects it
                    let response = ui
                        .interact(row, ui.id().with(("backup", index)), egui::Sense::click())
                        .on_hover_text(file.display().to_string());
                    if response.clicked() && !busy {
                        app.db.restore.selected = index;
                    }
                }
            });
            if busy {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    muted(ui, &p, "Backing up the current state, then restoring…");
                });
            }
            error_box(ui, &p, look, &app.db.restore.error);

            ui.add_space(14.0);
            let ready = !app.db.restore.backups.is_empty() && !busy;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if busy { "Restoring…" } else { "Restore" };
                let fill = if ready { p.accent_btn } else { p.faint };
                if filled_button(ui, &p, look, label, fill, 110.0).clicked()
                    && ready
                    && let Some((file, ..)) = app.db.restore.backups.get(app.db.restore.selected).cloned()
                {
                    app.db.restore.restoring = true;
                    app.db.restore.error.clear();
                    app.db_run("restore", vec![name.clone(), file.display().to_string()]);
                }
                if plain_button(ui, "Cancel", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
            });
        });
    }

    pub(super) fn trash_database_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "trash-database", 460.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            let name = app.db.trash.clone();
            heading(ui, &p, &format!("Move {name} to the trash?"));
            ui.add_space(4.0);
            muted(ui, &p, "The server is stopped and the instance folder moves to");
            ui.label(
                RichText::new(databases::root().join(".trash").display().to_string() + "/")
                    .font(FontId::monospace(12.5))
                    .color(p.text),
            );
            muted(ui, &p, "Nothing is deleted. Delete the folder there to free the space.");
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if filled_button(ui, &p, look, "Move to trash", p.red_btn, 130.0).clicked() {
                    app.dialog = Dialog::None;
                    app.db_run("remove", vec![name.clone()]);
                }
                if plain_button(ui, "Cancel", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
            });
        });
    }

    /// Tabs above the window's contents, and a line for an addon that is
    /// installed but cannot be used. Nothing at all without addons.
    pub(super) fn addon_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.palette;
        let notices: Vec<String> = [&self.db.addon, &self.apps.addon].iter().filter_map(|a| a.notice()).collect();
        let (db, apps) = (self.db.addon == Addon::Ready, self.apps.addon == Addon::Ready);
        if (self.tab == super::Tab::Databases && !db) || (self.tab == super::Tab::Apps && !apps) {
            self.tab = super::Tab::Modules;
        }
        if !db && !apps && notices.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            if db || apps {
                let databases = format!("Databases  {}", self.db.instances.len());
                let apps_label = format!("Apps  {}", self.apps.apps.len());
                let mut options = vec![(super::Tab::Modules, "Modules")];
                if db {
                    options.push((super::Tab::Databases, databases.as_str()));
                }
                if apps {
                    options.push((super::Tab::Apps, apps_label.as_str()));
                }
                segmented(ui, &p, &mut self.tab, &options, true);
            }
            for notice in &notices {
                ui.add_space(6.0);
                ui.label(RichText::new(notice).size(12.5).color(p.red));
            }
        });
    }
}

/// The files in an instance's backups/ folder, newest first.
fn list_backups(dir: &std::path::Path) -> Vec<(std::path::PathBuf, u64, String, bool)> {
    let mut found: Vec<(std::time::SystemTime, std::path::PathBuf, u64)> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| {
                    let meta = e.metadata().ok().filter(|m| m.is_file())?;
                    Some((meta.modified().ok()?, e.path(), meta.len()))
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort_by_key(|b| std::cmp::Reverse(b.0));
    found
        .into_iter()
        .map(|(time, path, size)| {
            let when = chrono::DateTime::<chrono::Local>::from(time).format("%Y-%m-%d  %H:%M:%S").to_string();
            let before = path.to_string_lossy().contains("-before-restore.");
            (path, size, when, before)
        })
        .collect()
}
