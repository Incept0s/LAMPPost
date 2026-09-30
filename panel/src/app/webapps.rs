//! The Apps tab (lamppost-node addon): Vite and other npm dev servers.
//!
//! Same pattern as the Databases tab: state from the app folders (apps.rs),
//! every action a "lamppost app ..." in the background.
use super::{App, Dialog, Msg};
use crate::addons::Addon;
use crate::apps::{self, NodeInfo, Runtime, WebApp};
use crate::settings::{which, Look};
use crate::widgets::{card, cell, error_box, filled_button, heading, muted, plain_button, section, switch, tag, tile};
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
    new: NewApp,
    packages: Packages,
    remove: String,
    copied: Option<(String, Instant)>,
    autostarted: bool,
    // Node.js versions: installed ones, and (once asked) available ones
    runtimes: Vec<Runtime>,
    available: Vec<Runtime>,
    nodes_loading: bool,
    /// the last full list could not reach nodejs.org
    nodejs_org_unreachable: bool,
    /// the version being installed or removed
    node_busy: Option<String>,
    node_error: String,
    /// "Node.js version" for one app: (app, chosen id)
    choose: (String, String),
}

/// The templates of "npm create vite" that lamppost-node offers.
const TEMPLATES: [(&str, &str); 16] = [
    ("react", "React"),
    ("react-ts", "React + TypeScript"),
    ("react-swc", "React (SWC)"),
    ("react-swc-ts", "React (SWC) + TypeScript"),
    ("vue", "Vue"),
    ("vue-ts", "Vue + TypeScript"),
    ("svelte", "Svelte"),
    ("svelte-ts", "Svelte + TypeScript"),
    ("preact", "Preact"),
    ("preact-ts", "Preact + TypeScript"),
    ("solid", "Solid"),
    ("solid-ts", "Solid + TypeScript"),
    ("lit", "Lit"),
    ("lit-ts", "Lit + TypeScript"),
    ("vanilla", "Plain JavaScript"),
    ("vanilla-ts", "Plain TypeScript"),
];

/// "New app": a Vite project from a template, installed and registered.
#[derive(Default)]
struct NewApp {
    name: String,
    /// the Node.js version it is created and runs with ("default" or an id)
    node: String,
    template: usize,
    parent: String,
    port: String,
    autostart: bool,
    start: bool,
    creating: bool,
    error: String,
    focus: bool,
}

/// "Add packages": npm install in one app's project.
#[derive(Default)]
struct Packages {
    app: String,
    text: String,
    dev: bool,
    installing: bool,
    error: String,
    focus: bool,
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
            new: NewApp::default(),
            packages: Packages::default(),
            remove: String::new(),
            copied: None,
            autostarted: false,
            runtimes: Vec::new(),
            available: Vec::new(),
            nodes_loading: false,
            nodejs_org_unreachable: false,
            node_busy: None,
            node_error: String::new(),
            choose: (String::new(), String::new()),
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
    Packages(String),
    NpmInstall(String),
    ChooseNode(String),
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
            self.app_run("nodes", Vec::new(), vec!["--installed".into()]);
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
            "restart" => Some("Restarting"),
            "remove" => Some("Removing"),
            "install" => Some("Installing"),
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
        // start/stop take several apps; the rest one app, then other arguments
        // (package names like react-router look like app names too)
        let several = matches!(verb, "start" | "stop" | "restart");
        // the Node.js commands name a version (distro-24 looks like an app name)
        let names_app = !matches!(verb, "nodes" | "node" | "node-install" | "node-remove" | "default-node");
        let names: Vec<String> = args
            .iter()
            .skip(2)
            .take(if !names_app { 0 } else if several { usize::MAX } else { 1 })
            .take_while(|a| !a.starts_with("--"))
            .filter(|a| databases::valid_name(a))
            .cloned()
            .collect();
        let source = if names.len() == 1 { names[0].clone() } else { "apps".to_string() };
        // a new app starts once its creation is in the log
        let mut start_after: Option<String> = None;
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
            "nodes" => {
                if code == 0 {
                    let (installed, available) = apps::parse_nodes(&output);
                    self.apps.runtimes = installed;
                    if !args.iter().any(|a| a == "--installed") {
                        self.apps.available = available;
                        self.apps.nodejs_org_unreachable = output.contains("nodejs_org = unreachable");
                    }
                } else if !args.iter().any(|a| a == "--installed") {
                    self.apps.node_error = output.trim().to_string();
                }
                if !args.iter().any(|a| a == "--installed") {
                    self.apps.nodes_loading = false;
                }
                return;
            }
            "default-node" => {
                self.apps.node_busy = None;
                if code == 0 {
                    // apps that follow the default switch now: restart the running ones
                    let following: Vec<String> =
                        self.apps.apps.iter().filter(|a| a.node.is_empty() && a.running()).map(|a| a.name.clone()).collect();
                    if !following.is_empty() {
                        self.app_run("restart", following, Vec::new());
                    }
                    self.app_run("node", Vec::new(), Vec::new());
                } else {
                    self.apps.node_error = output.trim().to_string();
                }
                self.apps.nodes_loading = true;
                self.app_run("nodes", Vec::new(), Vec::new());
            }
            "node-install" | "node-remove" => {
                self.apps.node_busy = None;
                if code != 0 {
                    self.apps.node_error = output.trim().to_string();
                }
                // the lists changed either way
                self.apps.nodes_loading = true;
                self.app_run("nodes", Vec::new(), Vec::new());
            }
            "use-node" => {
                if code == 0 {
                    if self.dialog == Dialog::AppNode {
                        self.dialog = Dialog::None;
                    }
                    // a running app switches right away
                    if let Some(name) = names.first()
                        && self.apps.apps.iter().any(|a| a.name == *name && a.running())
                    {
                        start_after = Some(format!("restart:{name}"));
                    }
                }
            }
            "install" => {
                self.apps.packages.installing = false;
                if code == 0 {
                    if self.dialog == Dialog::AppPackages {
                        self.dialog = Dialog::None;
                    }
                } else {
                    self.apps.packages.error = output.trim().to_string();
                }
            }
            "new" => {
                self.apps.new.creating = false;
                if code == 0 {
                    if self.dialog == Dialog::NewApp {
                        self.dialog = Dialog::None;
                    }
                    if self.apps.new.start {
                        start_after = names.first().cloned();
                    }
                } else {
                    self.apps.new.error = output.trim().to_string();
                }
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
        match start_after {
            Some(name) if name.starts_with("restart:") => {
                let name = name.trim_start_matches("restart:").to_string();
                self.app_run("restart", vec![name], Vec::new());
            }
            Some(name) => self.app_run("start", vec![name], Vec::new()),
            None => {}
        }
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
        let mut new = false;
        let mut node_versions = false;
        let mut start_all = false;
        let mut stop_all = false;
        let stopped = self.apps.apps.iter().any(|a| !a.running() && a.busy.is_none());
        let started = self.apps.apps.iter().any(|a| a.running() && a.busy.is_none());
        let about = match &self.apps.node {
            Some(n) if !n.version.is_empty() => {
                let source = if n.id == "distribution" || n.id.is_empty() { "distribution".to_string() } else { n.id.clone() };
                format!("Default: Node.js {} ({source}), npm {}  ·  {}", n.version, n.npm_version, n.path)
            }
            _ => "Vite and other npm dev servers, each on its own port on 127.0.0.1".to_string(),
        };
        // buttons first (right to left), the line takes what is left and is
        // shortened rather than running under them
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
            new = filled_button(ui, &p, look, "New app", p.accent_btn, 96.0).clicked();
            add = ui
                .add(egui::Button::new("Add existing").min_size(Vec2::new(104.0, 30.0)))
                .on_hover_text("Register a project folder you already have")
                .clicked();
            if ui
                .add(egui::Button::new("Node.js…").min_size(Vec2::new(86.0, 30.0)))
                .on_hover_text("Install other Node.js versions")
                .clicked()
            {
                node_versions = true;
            }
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
        if new {
            self.open_new_app();
        }
        if node_versions {
            self.open_node_versions();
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
                    muted(ui, &p, "Start a new one with New app, add a project folder with Add existing, or on the command line:");
                    ui.label(
                        RichText::new("lamppost app new shop --template react --in ~/projects")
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
            let missing = app.node_missing();
            let subtitle = match app.node_label() {
                Some(_) if missing => format!("its Node.js is gone - choose another  ·  {}", app.path),
                Some(node) => format!("{node}  ·  {}", app.path),
                None => app.path.clone(),
            };
            let colour = if missing { p.red } else { p.muted };
            text_ui.add(egui::Label::new(RichText::new(subtitle).size(11.5).color(colour)).truncate());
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
                if ui.add_enabled(busy.is_none(), egui::Button::new("Add packages…")).clicked() {
                    actions.push(RowAction::Packages(name.clone()));
                    ui.close();
                }
                if ui.add_enabled(busy.is_none(), egui::Button::new("Node.js version…")).clicked() {
                    actions.push(RowAction::ChooseNode(name.clone()));
                    ui.close();
                }
                if ui
                    .add_enabled(busy.is_none(), egui::Button::new("Install packages (npm install)"))
                    .on_hover_text("Installs everything its package.json lists")
                    .clicked()
                {
                    actions.push(RowAction::NpmInstall(name.clone()));
                    ui.close();
                }
                ui.separator();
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
            RowAction::Packages(name) => {
                self.apps.packages = Packages { app: name, focus: true, ..Packages::default() };
                self.dialog = Dialog::AppPackages;
            }
            RowAction::NpmInstall(name) => self.app_run("install", vec![name], Vec::new()),
            RowAction::ChooseNode(name) => {
                let node = self.apps.apps.iter().find(|a| a.name == name).map(|a| a.node.clone()).unwrap_or_default();
                let current = self
                    .apps
                    .runtimes
                    .iter()
                    .find(|r| !node.is_empty() && r.path == node)
                    .map(|r| r.id.clone())
                    .unwrap_or_else(|| "default".into());
                self.apps.choose = (name, current);
                self.dialog = Dialog::AppNode;
                self.app_run("nodes", Vec::new(), vec!["--installed".into()]);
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
            error_box(ui, &p, look, &app.apps.add.error);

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

impl App {
    fn open_new_app(&mut self) {
        let home = std::env::var("HOME").unwrap_or_default();
        let port = self.apps.node.as_ref().and_then(|n| n.next_port).map(|p| p.to_string()).unwrap_or_default();
        self.apps.new = NewApp {
            parent: format!("{home}/projects"),
            node: "default".into(),
            port,
            focus: true,
            start: true,
            ..NewApp::default()
        };
        self.dialog = Dialog::NewApp;
        self.app_run("node", Vec::new(), Vec::new());
        self.app_run("nodes", Vec::new(), vec!["--installed".into()]);
    }

    pub(super) fn new_app_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "new-app", 560.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            heading(ui, &p, "New app");
            muted(ui, &p, "A new Vite project from a template: downloaded, installed and added, ready to start.");
            ui.spacing_mut().item_spacing.y = 6.0;
            let busy = app.apps.new.creating;

            section(ui, &p, "NAME");
            let edit = ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut app.apps.new.name).hint_text("for example dashboard").desired_width(f32::INFINITY),
            );
            if app.apps.new.focus {
                edit.request_focus();
                app.apps.new.focus = false;
            }
            if edit.changed() {
                app.apps.new.name = app.apps.new.name.to_lowercase().replace(' ', "-");
                app.apps.new.error.clear();
            }
            let name = app.apps.new.name.clone();
            let folder = format!("{}/{}", expand_home(app.apps.new.parent.trim()).trim_end_matches('/'), name);
            let name_problem = if name.is_empty() {
                None
            } else if !databases::valid_name(&name) {
                Some("2-31 characters: a-z, 0-9 and \"-\", starting with a letter".to_string())
            } else if apps::root().join(&name).exists() {
                Some("An app with this name already exists".to_string())
            } else if std::path::Path::new(&folder).exists() {
                Some(format!("{folder} exists already"))
            } else {
                None
            };
            if let Some(problem) = &name_problem {
                ui.label(RichText::new(problem).size(12.0).color(p.red));
            }

            section(ui, &p, "FRAMEWORK");
            ui.add_enabled_ui(!busy, |ui| {
                egui::ComboBox::from_id_salt("new-app-template")
                    .width(260.0)
                    .selected_text(TEMPLATES[app.apps.new.template].1)
                    .show_ui(ui, |ui| {
                        for (index, (_, label)) in TEMPLATES.iter().enumerate() {
                            ui.selectable_value(&mut app.apps.new.template, index, *label);
                        }
                    });
            });

            if app.apps.runtimes.len() > 1 {
                section(ui, &p, "NODE.JS");
                ui.add_enabled_ui(!busy, |ui| {
                    let runtimes = app.apps.runtimes.clone();
                    let default = follow_default_label(&runtimes);
                    let current = runtimes
                        .iter()
                        .find(|r| r.id == app.apps.new.node)
                        .map(runtime_label)
                        .unwrap_or_else(|| default.clone());
                    egui::ComboBox::from_id_salt("new-app-node").width(300.0).selected_text(current).show_ui(ui, |ui| {
                        ui.selectable_value(&mut app.apps.new.node, "default".to_string(), default);
                        for runtime in &runtimes {
                            ui.selectable_value(&mut app.apps.new.node, runtime.id.clone(), runtime_label(runtime));
                        }
                    });
                });
            }

            section(ui, &p, "CREATE IN");
            ui.horizontal(|ui| {
                ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut app.apps.new.parent).desired_width(ui.available_width() - 100.0),
                );
                let pickers = which("zenity").is_some() || which("kdialog").is_some();
                if ui.add_enabled(pickers && !busy, egui::Button::new("Browse…").min_size(Vec2::new(90.0, 28.0))).clicked()
                    && let Some(chosen) = pick_folder()
                {
                    app.apps.new.parent = chosen;
                }
            });
            muted(ui, &p, &format!("The project: {}", if name.is_empty() { "<name>".to_string() } else { folder.clone() }));

            section(ui, &p, "PORT AND OPTIONS");
            ui.horizontal(|ui| {
                ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut app.apps.new.port).desired_width(80.0).font(FontId::monospace(13.0)),
                );
                if let Some(next) = app.apps.node.as_ref().and_then(|n| n.next_port) {
                    muted(ui, &p, &format!("next free port: {next}"));
                }
            });
            let port_problem = app.app_port_problem(&app.apps.new.port);
            if let Some(problem) = &port_problem {
                ui.label(RichText::new(problem).size(12.0).color(p.red));
            }
            crate::widgets::square_ticks(ui);
            ui.add_enabled_ui(!busy, |ui| {
                ui.checkbox(&mut app.apps.new.start, "Start it when it is ready");
                ui.checkbox(&mut app.apps.new.autostart, "Start it whenever the control panel opens");
            });

            let node_missing = app.apps.node.as_ref().is_some_and(|n| n.version.is_empty());
            if node_missing {
                let install = app.apps.node.as_ref().map(|n| n.install.clone()).unwrap_or_default();
                ui.label(RichText::new(format!("Node.js is not installed. {install}")).size(12.0).color(p.red));
            }
            if busy {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    muted(ui, &p, "Downloading the template and its packages from the npm registry…");
                });
            }
            error_box(ui, &p, look, &app.apps.new.error);

            ui.add_space(12.0);
            let ready = databases::valid_name(&name)
                && name_problem.is_none()
                && port_problem.is_none()
                && !app.apps.new.parent.trim().is_empty()
                && !node_missing
                && !busy;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if busy { "Creating…" } else { "Create" };
                let fill = if ready { p.accent_btn } else { p.faint };
                if filled_button(ui, &p, look, label, fill, 110.0).clicked() && ready {
                    app.create_app();
                }
                if plain_button(ui, "Cancel", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
            });
        });
    }

    fn create_app(&mut self) {
        let new = &mut self.apps.new;
        new.creating = true;
        new.error.clear();
        let mut extra = vec![
            "--template".to_string(),
            TEMPLATES[new.template].0.to_string(),
            "--in".to_string(),
            expand_home(new.parent.trim()),
        ];
        let next = self.apps.node.as_ref().and_then(|n| n.next_port).map(|p| p.to_string());
        if Some(new.port.trim().to_string()) != next {
            extra.extend(["--port".to_string(), new.port.trim().to_string()]);
        }
        if new.autostart {
            extra.push("--autostart".into());
        }
        if new.node != "default" {
            extra.extend(["--node".to_string(), new.node.clone()]);
        }
        let name = new.name.clone();
        self.app_run("new", vec![name], extra);
    }

    pub(super) fn packages_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "app-packages", 560.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            let name = app.apps.packages.app.clone();
            let path = app.apps.apps.iter().find(|a| a.name == name).map(|a| a.path.clone()).unwrap_or_default();
            heading(ui, &p, &format!("Add packages to {name}"));
            muted(ui, &p, &format!("npm installs them in {path} and adds them to its package.json."));
            ui.spacing_mut().item_spacing.y = 6.0;
            let busy = app.apps.packages.installing;

            section(ui, &p, "PACKAGES");
            let edit = ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut app.apps.packages.text)
                    .hint_text("for example react-router @tanstack/react-query")
                    .font(FontId::monospace(13.0))
                    .desired_width(f32::INFINITY),
            );
            if app.apps.packages.focus {
                edit.request_focus();
                app.apps.packages.focus = false;
            }
            if edit.changed() {
                app.apps.packages.error.clear();
            }
            let packages: Vec<String> = app.apps.packages.text.split_whitespace().map(str::to_string).collect();
            let wrong: Vec<&String> = packages.iter().filter(|p| !valid_package(p)).collect();
            if wrong.is_empty() {
                muted(ui, &p, "Several at once, separated by spaces. A version goes after @: react-router@7");
            } else {
                let hint = if wrong.iter().any(|w| w.starts_with('@') && !w.contains('/')) {
                    " - names with @ look like @owner/name, React itself is just react"
                } else {
                    ""
                };
                let list = wrong.iter().map(|w| w.as_str()).collect::<Vec<_>>().join(", ");
                ui.label(RichText::new(format!("Not a package name: {list}{hint}")).size(12.0).color(p.red));
            }
            crate::widgets::square_ticks(ui);
            ui.add_enabled_ui(!busy, |ui| {
                ui.checkbox(&mut app.apps.packages.dev, "Only for development (--save-dev), like types and test tools");
            });
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    muted(ui, &p, "npm is downloading…");
                });
            }
            error_box(ui, &p, look, &app.apps.packages.error);

            ui.add_space(12.0);
            let ready = !packages.is_empty() && wrong.is_empty() && !busy;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if busy { "Installing…" } else { "Install" };
                let fill = if ready { p.accent_btn } else { p.faint };
                if filled_button(ui, &p, look, label, fill, 110.0).clicked() && ready {
                    app.apps.packages.installing = true;
                    app.apps.packages.error.clear();
                    let mut extra = Vec::new();
                    if app.apps.packages.dev {
                        extra.push("--dev".to_string());
                    }
                    extra.extend(packages.clone());
                    app.app_run("install", vec![name.clone()], extra);
                }
                if plain_button(ui, "Cancel", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
            });
        });
    }
}

/// The rule lamppost-node applies: a registry package, "name" or
/// "@owner/name", optionally "@version" - no options, paths or URLs.
fn valid_package(text: &str) -> bool {
    let part = |s: &str| {
        let bytes = s.as_bytes();
        !bytes.is_empty()
            && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
            && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._~-".contains(b))
    };
    let (scope, rest) = match text.strip_prefix('@') {
        Some(scoped) => match scoped.split_once('/') {
            Some((scope, rest)) => (Some(scope), rest),
            None => return false,
        },
        None => (None, text),
    };
    if scope.is_some_and(|s| !part(s)) {
        return false;
    }
    let (name, version) = match rest.split_once('@') {
        Some((name, version)) => (name, Some(version)),
        None => (rest, None),
    };
    part(name)
        && version.is_none_or(|v| {
            !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"._~^<>=*|+-".contains(&b))
        })
}

impl App {
    fn open_node_versions(&mut self) {
        self.apps.nodes_loading = true;
        self.apps.node_error.clear();
        self.dialog = Dialog::NodeVersions;
        self.app_run("nodes", Vec::new(), Vec::new());
    }

    pub(super) fn node_versions_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "node-versions", 560.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            heading(ui, &p, "Node.js versions");
            muted(
                ui,
                &p,
                "Each app runs with the version chosen in its menu (Node.js version). Versions from your \
                 distribution are updated with it; versions from nodejs.org only when you download a newer one here.",
            );
            ui.spacing_mut().item_spacing.y = 0.0;
            let busy = app.apps.node_busy.clone();
            let mut action: Option<(&'static str, String)> = None;

            section(ui, &p, "INSTALLED");
            for (index, runtime) in app.apps.runtimes.clone().iter().enumerate() {
                node_row(ui, &p, index, runtime, |ui| {
                    if runtime.source == "nodejs.org" {
                        let free = runtime.apps == 0 && !runtime.default && busy.is_none();
                        let why = if runtime.default {
                            "It is the default - make another version the default first"
                        } else if runtime.apps > 0 {
                            "Used by an app - give it another version first"
                        } else {
                            ""
                        };
                        if ui.add_enabled(free, egui::Button::new("Remove").min_size(Vec2::new(80.0, 28.0)))
                            .on_disabled_hover_text(why)
                            .clicked()
                        {
                            action = Some(("node-remove", runtime.id.clone()));
                        }
                    }
                    if !runtime.default
                        && ui
                            .add_enabled(busy.is_none(), egui::Button::new("Make default").min_size(Vec2::new(110.0, 28.0)))
                            .on_hover_text("Apps without their own choice use this version from their next start")
                            .clicked()
                    {
                        action = Some(("default-node", runtime.id.clone()));
                    }
                    let used = match runtime.apps {
                        0 => String::new(),
                        1 => "1 app".into(),
                        n => format!("{n} apps"),
                    };
                    ui.label(RichText::new(used).size(12.0).color(p.muted));
                });
            }

            section(ui, &p, "AVAILABLE");
            if app.apps.nodes_loading {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    muted(ui, &p, "Asking your distribution and nodejs.org…");
                });
            } else {
                if app.apps.nodejs_org_unreachable {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("nodejs.org could not be reached - its versions are missing here. Try again later.")
                            .size(12.0)
                            .color(p.red),
                    );
                }
                if app.apps.available.is_empty() && !app.apps.nodejs_org_unreachable {
                    ui.add_space(8.0);
                    muted(ui, &p, "Nothing newer to install.");
                }
            }
            for (index, runtime) in app.apps.available.clone().iter().enumerate() {
                node_row(ui, &p, index, runtime, |ui| {
                    if busy.as_deref() == Some(runtime.id.as_str()) {
                        ui.spinner();
                        return;
                    }
                    let (label, tip) = if runtime.source == "nodejs.org" {
                        ("Download", "Downloads the official build and checks its SHA-256 sum")
                    } else {
                        ("Install", "Installs the distribution's package - asks for your password")
                    };
                    if ui
                        .add_enabled(busy.is_none(), egui::Button::new(label).min_size(Vec2::new(90.0, 28.0)))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        action = Some(("node-install", runtime.id.clone()));
                    }
                });
            }
            error_box(ui, &p, look, &app.apps.node_error);

            if let Some((verb, id)) = action {
                app.apps.node_busy = Some(id.clone());
                app.apps.node_error.clear();
                app.app_run(verb, Vec::new(), vec![id]);
            }
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if plain_button(ui, "Close", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
                if busy.is_some() {
                    ui.spinner();
                    muted(ui, &p, "Working…");
                }
            });
        });
    }

    pub(super) fn app_node_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "app-node", 460.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            let name = app.apps.choose.0.clone();
            heading(ui, &p, &format!("Node.js for {name}"));
            muted(ui, &p, "A running app restarts with the new version. \"Default\" follows the default when it changes.");
            ui.add_space(8.0);
            crate::widgets::square_ticks(ui);
            let runtimes = app.apps.runtimes.clone();
            ui.radio_value(&mut app.apps.choose.1, "default".to_string(), follow_default_label(&runtimes))
                .on_hover_text("Changes along when the default changes");
            for runtime in runtimes {
                ui.radio_value(&mut app.apps.choose.1, runtime.id.clone(), runtime_label(&runtime));
            }
            ui.add_space(6.0);
            if ui.link("More versions…").clicked() {
                app.open_node_versions();
                return;
            }
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if filled_button(ui, &p, look, "Use", p.accent_btn, 90.0).clicked() {
                    let id = app.apps.choose.1.clone();
                    app.app_run("use-node", vec![name.clone()], vec![id]);
                }
                if plain_button(ui, "Cancel", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
            });
        });
    }
}

/// "22.23.1 - distribution, default", "26.10.0 - nodejs.org"
fn runtime_label(runtime: &Runtime) -> String {
    let default = if runtime.default { ", the default" } else { "" };
    format!("Node.js {}  ({}{default})", runtime.version, runtime.source)
}

/// "Default (now Node.js 26.10.0)": following the default, whichever it is
fn follow_default_label(runtimes: &[Runtime]) -> String {
    match runtimes.iter().find(|r| r.default) {
        Some(default) => format!("Default  (now Node.js {})", default.version),
        None => "Default".to_string(),
    }
}

/// One version in the Node.js dialog; `right` adds its buttons on the right.
fn node_row(ui: &mut egui::Ui, p: &crate::theme::Palette, index: usize, runtime: &Runtime, right: impl FnOnce(&mut egui::Ui)) {
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), egui::Sense::hover());
    // a line between rows, no stripes: the source tags use the stripe colour
    if index > 0 {
        let line = egui::Rect::from_min_size(row.left_top(), Vec2::new(row.width(), 1.0));
        ui.painter().rect_filled(line, 0.0, p.border);
    }
    let mut line = ui.new_child(
        egui::UiBuilder::new().max_rect(row.shrink2(Vec2::new(10.0, 0.0))).layout(Layout::left_to_right(Align::Center)),
    );
    line.spacing_mut().item_spacing.x = 8.0;
    cell(&mut line, 90.0, false, |ui| {
        ui.label(RichText::new(&runtime.version).font(FontId::new(14.0, theme::semibold())).color(p.text));
    });
    tag(&mut line, &runtime.source, p.muted, p.card_alt);
    if runtime.default {
        tag(&mut line, "default", p.accent, p.accent_soft);
    }
    if runtime.source == "nodejs.org" && runtime.path.is_empty() {
        let lts = if runtime.lts.is_empty() { "Current".to_string() } else { format!("LTS {}", runtime.lts) };
        tag(&mut line, &lts, p.green, p.green_soft);
    }
    line.with_layout(Layout::right_to_left(Align::Center), right);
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

#[cfg(test)]
mod tests {
    use super::valid_package;

    #[test]
    fn package_names() {
        for good in ["react", "react-dom", "@tanstack/react-query", "@vitejs/plugin-react", "react-router@7", "vite@^7.1.0", "@types/node@latest"] {
            assert!(valid_package(good), "{good}");
        }
        for bad in ["@react", "React", "-g", "--save", "../x", "https://x.y/z.tgz", "git+ssh://x", "a;rm", "react@", "@/x"] {
            assert!(!valid_package(bad), "{bad}");
        }
    }
}
