//! The Apps tab (lamppost-node addon): Vite and other npm dev servers.
//!
//! Same pattern as the Databases tab: state from the app folders (apps.rs),
//! every action a "lamppost app ..." in the background.
use super::{App, Dialog, Msg};
use crate::addons::Addon;
use crate::apps::{self, NodeInfo, WebApp};
use crate::settings::{which, Look};
use crate::widgets::{card, cell, filled_button, heading, muted, plain_button, section, switch, tile};
use crate::{addons, cli, databases, theme};
use eframe::egui::{self, Align, FontId, Layout, RichText, Vec2};
use std::time::{Duration, Instant};

const LOG_SHARE: f32 = 0.4;
const LOG_MIN: f32 = 135.0;
const LOG_MAX: f32 = 180.0;
const RESERVED_PORTS: [u16; 7] = [21, 25, 80, 443, 3306, 8005, 8080];

const GAP: f32 = 6.0;
const W_DOT: f32 = 14.0;
const W_STATUS: f32 = 64.0;
const W_PORT: f32 = 68.0;
const W_AUTO: f32 = 38.0;
const W_START: f32 = 84.0;
const W_OPEN: f32 = 62.0;
const W_LOGS: f32 = 56.0;
const W_MENU: f32 = 30.0;

/// what "npm create vite" projects need; $PORT is set by lamppost-node
const DEFAULT_COMMAND: &str = "npm run dev -- --host 127.0.0.1 --port $PORT --strictPort";

pub(super) struct AppsState {
    pub addon: Addon,
    pub apps: Vec<WebApp>,
    node: Option<NodeInfo>,
    node_asked: bool,
    add: AddApp,
    remove: String,
    copied: Option<(String, Instant)>,
    autostarted: bool,
}

#[derive(Default)]
struct AddApp {
    name: String,
    path: String,
    port: String,
    command: String,
    autostart: bool,
    adding: bool,
    error: String,
    focus: bool,
}

impl AppsState {
    pub fn new() -> AppsState {
        AppsState {
            addon: addons::state("node"),
            apps: Vec::new(),
            node: None,
            node_asked: false,
            add: AddApp::default(),
            remove: String::new(),
            copied: None,
            autostarted: false,
        }
    }
}

enum RowAction {
    Toggle(String),
    Open(String),
    Logs(String),
    Copy(String, String),
    Autostart(String, bool),
    Folder(String),
    Remove(String),
}

impl App {
    /// Called with the module poll: files only, no programs.
    pub(super) fn refresh_apps(&mut self) {
        self.apps.addon = addons::state("node");
        if self.apps.addon != Addon::Ready {
            self.apps.apps.clear();
            return;
        }
        if !self.apps.node_asked {
            self.apps.node_asked = true;
            self.app_run("node", Vec::new(), Vec::new());
        }
        let before: Vec<(String, bool)> = self.apps.apps.iter().map(|a| (a.name.clone(), a.running())).collect();
        apps::refresh(&mut self.apps.apps);
        let changes: Vec<(String, Option<i32>)> = self
            .apps
            .apps
            .iter()
            .filter(|a| before.iter().any(|(name, was)| *name == a.name && *was != a.running()))
            .map(|a| (a.name.clone(), a.pid))
            .collect();
        for (name, pid) in changes {
            match pid {
                Some(pid) => self.log(&name, format!("Running (PID {pid})")),
                None => self.log(&name, "Stopped"),
            }
        }
        if !self.apps.autostarted {
            self.apps.autostarted = true;
            let names: Vec<String> =
                self.apps.apps.iter().filter(|a| a.autostart && !a.running()).map(|a| a.name.clone()).collect();
            if !names.is_empty() {
                self.log("apps", format!("Autostart: {}", names.join(", ")));
                self.app_run("start", names, Vec::new());
            }
        }
    }

    /// "lamppost app <verb> <names...> <extra...>" in the background.
    fn app_run(&mut self, verb: &'static str, names: Vec<String>, extra: Vec<String>) {
        let label = match verb {
            "start" => Some("Starting"),
            "stop" => Some("Stopping"),
            "remove" => Some("Removing"),
            _ => None,
        };
        if let Some(label) = label {
            let all = names.is_empty();
            for app in &mut self.apps.apps {
                if all || names.contains(&app.name) {
                    app.busy = Some(label);
                }
            }
            let target = if all { "all apps".to_string() } else { names.join(", ") };
            self.log(if names.len() == 1 { &names[0] } else { "apps" }, format!("{label} {target} ..."));
        }
        let mut args = vec!["app".to_string(), verb.to_string()];
        args.extend(names);
        args.extend(extra);
        self.poll_faster();
        let tx = self.tx.clone();
        cli::run_lamppost(args.clone(), move |code, output| {
            let _ = tx.send(Msg::Apps { args, code, output });
            crate::wake_ui();
        });
    }

    pub(super) fn apps_finished(&mut self, args: Vec<String>, code: i32, output: String) {
        let verb = args.get(1).map(String::as_str).unwrap_or("");
        let names: Vec<String> = args
            .iter()
            .skip(2)
            .take_while(|a| !a.starts_with("--"))
            .filter(|a| databases::valid_name(a))
            .cloned()
            .collect();
        let source = if names.len() == 1 { names[0].clone() } else { "apps".to_string() };
        match verb {
            "node" => {
                if code == 0 {
                    let node = apps::parse_node(&output);
                    // say it once, not every time the Add dialog asks again
                    let reported = self.apps.node.as_ref().is_some_and(|n| n.version.is_empty());
                    if node.version.is_empty() && !reported {
                        self.error("apps", format!("Node.js is not installed. Install it with: {}", node.install));
                    }
                    if self.dialog == Dialog::AddApp && self.apps.add.port.is_empty() {
                        self.apps.add.port = node.next_port.map(|p| p.to_string()).unwrap_or_default();
                    }
                    self.apps.node = Some(node);
                }
                return;
            }
            "add" => {
                self.apps.add.adding = false;
                if code == 0 {
                    if self.dialog == Dialog::AddApp {
                        self.dialog = Dialog::None;
                    }
                } else {
                    self.apps.add.error = output.trim().to_string();
                }
            }
            _ => {}
        }
        for raw in output.lines() {
            let bad = raw.starts_with("lamppost app:") || raw.to_lowercase().contains("failed");
            let line = raw.trim().trim_start_matches("lamppost app:").trim();
            if line.is_empty() || line.ends_with("...") || line.contains("already running") {
                continue;
            }
            self.push_log(&source, line.to_string(), bad);
        }
        if code != 0 {
            self.error(&source, format!("{verb} failed (exit code {code})"));
        }
        for app in &mut self.apps.apps {
            if names.is_empty() || names.contains(&app.name) {
                app.busy = None;
            }
        }
        self.poll_faster();
    }

    fn open_add_app(&mut self) {
        let port = self.apps.node.as_ref().and_then(|n| n.next_port).map(|p| p.to_string()).unwrap_or_default();
        self.apps.add = AddApp { command: DEFAULT_COMMAND.into(), port, focus: true, ..AddApp::default() };
        self.dialog = Dialog::AddApp;
        // ask again: the next free port may have changed
        self.app_run("node", Vec::new(), Vec::new());
    }

    // --------------------------------------------------------------- the tab
    pub(super) fn apps_tab(&mut self, ui: &mut egui::Ui) {
        let (p, look) = (self.palette, self.look);
        let running = self.apps.apps.iter().filter(|a| a.running()).count();
        let (node, node_missing) = match &self.apps.node {
            None => ("…".to_string(), false),
            Some(n) if n.version.is_empty() => ("not installed".to_string(), true),
            Some(n) => (format!("v{}", n.version), false),
        };
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 2.0 * 10.0) / 3.0;
            tile(ui, &p, look, width, "APPS", &self.apps.apps.len().to_string(), false);
            tile(ui, &p, look, width, "RUNNING", &format!("{running} of {}", self.apps.apps.len()), false);
            tile(ui, &p, look, width, "NODE.JS", &node, node_missing);
        });

        let mut add = false;
        let mut start_all = false;
        let mut stop_all = false;
        let stopped = self.apps.apps.iter().any(|a| !a.running() && a.busy.is_none());
        let started = self.apps.apps.iter().any(|a| a.running() && a.busy.is_none());
        let about = match &self.apps.node {
            Some(n) if !n.version.is_empty() => format!("Apps run with {} (Node.js {}, npm {})", n.path, n.version, n.npm_version),
            _ => "Vite and other npm dev servers, each on its own port on 127.0.0.1".to_string(),
        };
        // buttons first (right to left), the line takes what is left and is
        // shortened rather than running under them
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
            add = filled_button(ui, &p, look, "Add app", p.accent_btn, 100.0).clicked();
            stop_all = ui.add_enabled(started, egui::Button::new("Stop all").min_size(Vec2::new(86.0, 30.0))).clicked();
            start_all = ui.add_enabled(stopped, egui::Button::new("Start all").min_size(Vec2::new(86.0, 30.0))).clicked();
            ui.add_space(12.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&about).size(12.5).color(p.muted)).truncate()).on_hover_text(&about);
            });
        });
        if add {
            self.open_add_app();
        }
        if start_all {
            self.app_run("start", Vec::new(), Vec::new());
        }
        if stop_all {
            self.app_run("stop", Vec::new(), Vec::new());
        }

        let log = (ui.available_height() * LOG_SHARE).clamp(LOG_MIN, LOG_MAX);
        let height = (ui.available_height() - log).max(120.0);
        let mut actions: Vec<RowAction> = Vec::new();
        card(ui, &p, look, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(height - 28.0);
            if self.apps.apps.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("No apps yet").font(FontId::new(16.0, theme::bold())).color(p.text));
                    ui.add_space(4.0);
                    muted(ui, &p, "Add a project folder with Add app, or on the command line:");
                    ui.label(
                        RichText::new("lamppost app add shop --path ~/projects/shop")
                            .font(FontId::monospace(12.5))
                            .color(p.text),
                    );
                });
                return;
            }
            let fixed = [W_DOT, W_STATUS, W_PORT, W_AUTO, W_START, W_OPEN, W_LOGS, W_MENU];
            let name_width = (ui.available_width() - 12.0 - fixed.iter().sum::<f32>() - fixed.len() as f32 * GAP).max(90.0);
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
                head(ui, W_PORT, "PORT");
                head(ui, W_AUTO, "AUTO");
            });
            let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().rect_filled(line, 0.0, p.border);
            let rows_height = ui.available_height();
            egui::ScrollArea::vertical()
                .id_salt("app-rows")
                .max_height(rows_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for index in 0..self.apps.apps.len() {
                        if index > 0 {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 0.0, p.border);
                        }
                        self.app_row(ui, index, name_width, &mut actions);
                    }
                });
        });
        let ctx = ui.ctx().clone();
        for action in actions {
            self.app_action(&ctx, action);
        }
    }

    fn app_row(&self, ui: &mut egui::Ui, index: usize, name_width: f32, actions: &mut Vec<RowAction>) {
        let (p, look) = (self.palette, self.look);
        let app = &self.apps.apps[index];
        let name = app.name.clone();
        let (running, busy) = (app.running(), app.busy);
        let url = app.url();
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 46.0), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            crate::widgets::dot(ui, &p, running, busy.is_some());

            let (rect, response) = ui.allocate_exact_size(Vec2::new(name_width, 40.0), egui::Sense::hover());
            let mut text_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)));
            text_ui.spacing_mut().item_spacing.y = 1.0;
            text_ui.add(egui::Label::new(RichText::new(&name).font(FontId::new(14.5, theme::bold())).color(p.text)).truncate());
            text_ui.add(egui::Label::new(RichText::new(&app.path).size(11.5).color(p.muted)).truncate());
            response.on_hover_text(format!("{}\n{}", app.path, app.command));

            let (status, colour) = match busy {
                Some(label) => (format!("{}…", label.to_lowercase()), p.accent),
                None if running => ("running".into(), p.green),
                None => ("stopped".into(), p.muted),
            };
            cell(ui, W_STATUS, false, |ui| {
                ui.label(RichText::new(status).font(FontId::new(12.5, theme::semibold())).color(colour));
            });

            let copied = self.apps.copied.as_ref().is_some_and(|(n, at)| *n == name && at.elapsed() < Duration::from_millis(1500));
            let label = if copied { "Copied".to_string() } else { app.port.map(|p| format!(":{p}")).unwrap_or_default() };
            let port = ui
                .add_sized(
                    [W_PORT, 26.0],
                    egui::Button::new(RichText::new(label).font(FontId::monospace(12.0)).color(if copied { p.green } else { p.text })),
                )
                .on_hover_text(format!("Copy the address\n{url}"));
            if port.clicked() {
                actions.push(RowAction::Copy(name.clone(), url.clone()));
            }

            let mut autostart = app.autostart;
            cell(ui, W_AUTO, false, |ui| {
                if switch(ui, &p, look, &mut autostart).on_hover_text("Start with the control panel").changed() {
                    actions.push(RowAction::Autostart(name.clone(), autostart));
                }
            });

            let (label, fill) = if running { ("Stop", p.red_btn) } else { ("Start", p.green_btn) };
            let radius = if look == Look::Classic { 3 } else { 10 };
            let button = egui::Button::new(RichText::new(label).font(FontId::new(13.5, theme::semibold())).color(p.on_color))
                .fill(fill)
                .stroke(egui::Stroke::NONE)
                .corner_radius(egui::CornerRadius::same(radius));
            if ui.add_sized([W_START, 30.0], button).clicked() && busy.is_none() {
                actions.push(RowAction::Toggle(name.clone()));
            }
            if ui.add_enabled_ui(running, |ui| ui.add_sized([W_OPEN, 30.0], egui::Button::new("Open"))).inner
                .on_hover_text(&url)
                .on_disabled_hover_text("Start the app first")
                .clicked()
            {
                actions.push(RowAction::Open(name.clone()));
            }
            if ui.add_sized([W_LOGS, 30.0], egui::Button::new("Logs")).on_hover_text("Follow its output in a terminal").clicked() {
                actions.push(RowAction::Logs(name.clone()));
            }
            let menu = ui.add_sized([W_MENU, 30.0], egui::Button::new("")).on_hover_text("More");
            for dx in [-5.0, 0.0, 5.0] {
                ui.painter().circle_filled(menu.rect.center() + Vec2::new(dx, 0.0), 1.6, p.text);
            }
            egui::Popup::menu(&menu).show(|ui| {
                ui.set_min_width(180.0);
                if ui.button("Open project folder").clicked() {
                    actions.push(RowAction::Folder(name.clone()));
                    ui.close();
                }
                ui.separator();
                if ui.add_enabled(busy.is_none(), egui::Button::new(RichText::new("Remove…").color(p.red))).clicked() {
                    actions.push(RowAction::Remove(name.clone()));
                    ui.close();
                }
            });
        });
    }

    fn app_action(&mut self, ctx: &egui::Context, action: RowAction) {
        let find = |app: &App, name: &str| app.apps.apps.iter().position(|a| a.name == name);
        match action {
            RowAction::Toggle(name) => {
                let running = self.apps.apps.iter().any(|a| a.name == name && a.running());
                self.app_run(if running { "stop" } else { "start" }, vec![name], Vec::new());
            }
            RowAction::Open(name) => {
                if let Some(i) = find(self, &name) {
                    let url = self.apps.apps[i].url();
                    self.log(&name, format!("Opening {url}"));
                    if !cli::open_url(&url) {
                        self.error(&name, "Could not open it - is xdg-open installed?");
                    }
                }
            }
            RowAction::Logs(name) => {
                let lamppost = crate::settings::path("lamppost").display().to_string();
                if !cli::open_terminal_running(&[lamppost, "app".into(), "logs".into(), name.clone()]) {
                    // no terminal: the log file in the editor instead
                    if let Some(i) = find(self, &name) {
                        let file = self.apps.apps[i].log_file();
                        self.open_entry(&file);
                    }
                }
            }
            RowAction::Copy(name, url) => {
                ctx.copy_text(url.clone());
                self.log(&name, format!("Copied: {url}"));
                self.apps.copied = Some((name, Instant::now()));
                ctx.request_repaint_after(Duration::from_millis(1600));
            }
            RowAction::Autostart(name, on) => {
                if let Some(app) = self.apps.apps.iter_mut().find(|a| a.name == name) {
                    match app.set_autostart(on) {
                        Ok(()) => self.log(&name, format!("Autostart {}", if on { "on" } else { "off" })),
                        Err(e) => self.error(&name, format!("Could not write instance.ini: {e}")),
                    }
                }
            }
            RowAction::Folder(name) => {
                if let Some(i) = find(self, &name) {
                    cli::open_path(std::path::Path::new(&self.apps.apps[i].path));
                }
            }
            RowAction::Remove(name) => {
                self.apps.remove = name;
                self.dialog = Dialog::RemoveApp;
            }
        }
    }

    // ------------------------------------------------------------ dialogs
    pub(super) fn add_app_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "add-app", 560.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            heading(ui, &p, "Add app");
            muted(ui, &p, "Registers a project folder. LAMPPost starts its dev server on 127.0.0.1; the folder stays as it is.");
            ui.spacing_mut().item_spacing.y = 6.0;

            section(ui, &p, "NAME");
            let edit = ui.add(
                egui::TextEdit::singleline(&mut app.apps.add.name).hint_text("for example shop").desired_width(f32::INFINITY),
            );
            if app.apps.add.focus {
                edit.request_focus();
                app.apps.add.focus = false;
            }
            if edit.changed() {
                app.apps.add.name = app.apps.add.name.to_lowercase().replace(' ', "-");
                app.apps.add.error.clear();
            }
            let name = app.apps.add.name.clone();
            let name_problem = if name.is_empty() {
                None
            } else if !databases::valid_name(&name) {
                Some("2-31 characters: a-z, 0-9 and \"-\", starting with a letter")
            } else if apps::root().join(&name).exists() {
                Some("An app with this name already exists")
            } else {
                None
            };
            if let Some(problem) = name_problem {
                ui.label(RichText::new(problem).size(12.0).color(p.red));
            }

            section(ui, &p, "PROJECT FOLDER");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.apps.add.path)
                        .hint_text("the folder with package.json")
                        .desired_width(ui.available_width() - 100.0),
                );
                let pickers = which("zenity").is_some() || which("kdialog").is_some();
                if ui.add_enabled(pickers, egui::Button::new("Browse…").min_size(Vec2::new(90.0, 28.0))).clicked()
                    && let Some(folder) = pick_folder()
                {
                    if app.apps.add.name.is_empty() {
                        // suggest a name from the folder
                        let base = std::path::Path::new(&folder).file_name().map(|f| f.to_string_lossy().to_lowercase());
                        if let Some(base) = base {
                            let base = base.replace([' ', '_', '.'], "-");
                            if databases::valid_name(&base) {
                                app.apps.add.name = base;
                            }
                        }
                    }
                    app.apps.add.path = folder;
                }
            });
            let folder = expand_home(app.apps.add.path.trim());
            let custom_command = app.apps.add.command.trim() != DEFAULT_COMMAND;
            let path_problem = if folder.is_empty() {
                None
            } else if !std::path::Path::new(&folder).is_dir() {
                Some("This folder does not exist".to_string())
            } else if !custom_command && !std::path::Path::new(&folder).join("package.json").is_file() {
                Some("No package.json in this folder - not an npm project".to_string())
            } else {
                None
            };
            match &path_problem {
                Some(problem) => {
                    ui.label(RichText::new(problem).size(12.0).color(p.red));
                }
                None if !folder.is_empty() && !std::path::Path::new(&folder).join("node_modules").is_dir() => {
                    muted(ui, &p, "Its packages are not installed yet: run npm install in it before the first start.");
                }
                None => {}
            }

            section(ui, &p, "PORT AND COMMAND");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut app.apps.add.port).desired_width(80.0).font(FontId::monospace(13.0)));
                if let Some(next) = app.apps.node.as_ref().and_then(|n| n.next_port) {
                    muted(ui, &p, &format!("next free port: {next}"));
                }
            });
            let port_problem = app.app_port_problem(&app.apps.add.port);
            if let Some(problem) = &port_problem {
                ui.label(RichText::new(problem).size(12.0).color(p.red));
            }
            ui.add(
                egui::TextEdit::singleline(&mut app.apps.add.command)
                    .font(FontId::monospace(12.5))
                    .desired_width(f32::INFINITY),
            );
            muted(ui, &p, "$PORT is replaced by the port above.");

            section(ui, &p, "OPTIONS");
            crate::widgets::square_ticks(ui);
            ui.checkbox(&mut app.apps.add.autostart, "Start it whenever the control panel opens");

            if app.apps.node.as_ref().is_some_and(|n| n.version.is_empty()) {
                let install = app.apps.node.as_ref().map(|n| n.install.clone()).unwrap_or_default();
                ui.label(RichText::new(format!("Node.js is not installed. {install}")).size(12.0).color(p.red));
            }
            if !app.apps.add.error.is_empty() {
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(p.red_soft)
                    .corner_radius(egui::CornerRadius::same(if look == Look::Classic { 2 } else { 8 }))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(&app.apps.add.error).font(FontId::monospace(12.0)).color(p.red));
                    });
            }

            ui.add_space(12.0);
            let ready = databases::valid_name(&name)
                && name_problem.is_none()
                && !folder.is_empty()
                && path_problem.is_none()
                && port_problem.is_none()
                && !app.apps.add.command.trim().is_empty()
                && !app.apps.add.adding;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if app.apps.add.adding { "Adding…" } else { "Add" };
                let fill = if ready { p.accent_btn } else { p.faint };
                if filled_button(ui, &p, look, label, fill, 100.0).clicked() && ready {
                    app.add_app(folder.clone());
                }
                if plain_button(ui, "Cancel", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
                if app.apps.add.adding {
                    ui.spinner();
                }
            });
        });
    }

    fn app_port_problem(&self, text: &str) -> Option<String> {
        let port = match text.trim().parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => return Some("Enter a port number between 1 and 65535".into()),
        };
        if RESERVED_PORTS.contains(&port) {
            return Some(format!("{port} belongs to one of LAMPPost's own modules"));
        }
        let taken = self.apps.apps.iter().find(|a| a.port == Some(port)).map(|a| a.name.clone()).or_else(|| {
            self.db.instances.iter().find(|i| i.port == Some(port)).map(|i| i.name.clone())
        });
        taken.map(|owner| format!("{port} is already assigned to {owner}"))
    }

    fn add_app(&mut self, folder: String) {
        let add = &mut self.apps.add;
        add.adding = true;
        add.error.clear();
        let mut extra = vec!["--path".to_string(), folder];
        let next = self.apps.node.as_ref().and_then(|n| n.next_port).map(|p| p.to_string());
        if Some(add.port.trim().to_string()) != next {
            extra.extend(["--port".to_string(), add.port.trim().to_string()]);
        }
        if add.command.trim() != DEFAULT_COMMAND {
            extra.extend(["--command".to_string(), add.command.trim().to_string()]);
        }
        if add.autostart {
            extra.push("--autostart".into());
        }
        let name = add.name.clone();
        self.app_run("add", vec![name], extra);
    }

    pub(super) fn remove_app_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "remove-app", 460.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            let name = app.apps.remove.clone();
            let path = app.apps.apps.iter().find(|a| a.name == name).map(|a| a.path.clone()).unwrap_or_default();
            heading(ui, &p, &format!("Remove {name}?"));
            ui.add_space(4.0);
            muted(ui, &p, "The app is stopped and no longer listed. Its project folder is not touched:");
            ui.label(RichText::new(&path).font(FontId::monospace(12.5)).color(p.text));
            muted(ui, &p, "Its settings and logs move to apps/.trash/.");
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if filled_button(ui, &p, look, "Remove", p.red_btn, 110.0).clicked() {
                    app.dialog = Dialog::None;
                    app.app_run("remove", vec![name.clone()], Vec::new());
                }
                if plain_button(ui, "Cancel", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
            });
        });
    }
}

/// "~/x" -> "/home/<user>/x"; lamppost-node gets absolute paths.
fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ if path == "~" => std::env::var("HOME").unwrap_or_default(),
        _ => path.to_string(),
    }
}

/// The desktop's folder chooser, when zenity or kdialog is there. It blocks
/// the window while open, like any modal chooser.
fn pick_folder() -> Option<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let output = if which("zenity").is_some() {
        std::process::Command::new("zenity")
            .args(["--file-selection", "--directory", "--title=Project folder", &format!("--filename={home}/")])
            .output()
    } else {
        std::process::Command::new("kdialog").args(["--getexistingdirectory", &home]).output()
    };
    let out = output.ok().filter(|o| o.status.success())?;
    let folder = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!folder.is_empty()).then_some(folder)
}
