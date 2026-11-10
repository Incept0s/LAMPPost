//! The "PHP versions" dialog: more PHP versions next to the distribution's,
//! and which folder of htdocs uses which. Everything it does is a
//! "lamppost php ..." command; the dialog shows what "php list --ini" says.
use super::{App, Dialog, Msg};
use crate::php::{self, Info};
use crate::widgets::{cell, error_box, filled_button, heading, muted, note_box, plain_button, section, tag};
use crate::{cli, theme};
use eframe::egui::{self, Align, FontId, Layout, RichText, Vec2};

#[derive(Default)]
pub struct PhpState {
    info: Info,
    loading: bool,
    /// what "lamppost php" is doing right now
    busy: Option<String>,
    error: String,
    /// a version waiting for the answer to "add this package source?"
    confirm: Option<String>,
}

impl App {
    pub(super) fn open_php_versions(&mut self) {
        self.php.loading = true;
        self.php.error.clear();
        self.php.confirm = None;
        self.dialog = Dialog::PhpVersions;
        self.php_run(vec!["list".into(), "--ini".into()], None);
    }

    /// "lamppost php <args>" in the background; `doing` is logged and shown
    /// while it runs.
    fn php_run(&mut self, args: Vec<String>, doing: Option<String>) {
        if let Some(doing) = &doing {
            self.log("PHP", format!("{doing} ..."));
            self.php.busy = Some(doing.clone());
            self.php.error.clear();
        }
        let mut all = vec!["php".to_string()];
        all.extend(args);
        let tx = self.tx.clone();
        cli::run_lamppost(all.clone(), move |code, output| {
            let _ = tx.send(Msg::Php { args: all, code, output });
            crate::wake_ui();
        });
    }

    pub(super) fn php_finished(&mut self, args: Vec<String>, code: i32, output: String) {
        let verb = args.get(1).map(String::as_str).unwrap_or("");
        if verb == "list" {
            self.php.loading = false;
            if code == 0 {
                self.php.info = php::parse(&output);
            } else {
                self.php.error = output.trim().to_string();
            }
            return;
        }
        self.php.busy = None;
        let version = args.get(2).cloned().unwrap_or_default();
        // the package manager talks a lot: only what LAMPPost itself says
        let lines: Vec<&str> = output.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if code == 0 {
            let said = match verb {
                "add" => format!("PHP {version} installed"),
                "remove" => format!("PHP {version} removed"),
                _ => lines.last().map(|l| l.to_string()).unwrap_or_default(),
            };
            self.log("PHP", said);
        } else {
            let tail = lines.iter().rev().take(6).rev().cloned().collect::<Vec<_>>().join("\n");
            self.error("PHP", format!("lamppost php {verb} {version} failed (exit code {code})"));
            self.php.error = if tail.is_empty() { format!("lamppost php {verb} failed") } else { tail };
        }
        // Apache may have been reloaded, versions and folders changed
        self.poll_faster();
        self.php_run(vec!["list".into(), "--ini".into()], None);
    }

    pub(super) fn php_versions_dialog(&mut self, ctx: &egui::Context) {
        self.modal(ctx, "php-versions", 600.0, |app, ui| {
            let (p, look) = (app.palette, app.look);
            let info = app.php.info.clone();
            heading(ui, &p, "PHP versions");
            // Homebrew's own php@<version> formulae: no extra source, no password
            let brew = cfg!(target_os = "macos");
            let password = if brew { "" } else { " - asks for your password" };
            let intro = if info.source.is_empty() {
                "More PHP versions are available on Fedora, Debian, Ubuntu and macOS only.".to_string()
            } else if brew {
                format!(
                    "Homebrew's PHP {} is always there and runs LAMPPost's own pages. More versions come \
                     from {}; they install next to it and never replace it.",
                    info.distribution, info.source
                )
            } else {
                format!(
                    "Your distribution's PHP {} is always there and runs LAMPPost's own pages. More versions come \
                     from {}, a package source outside your distribution; LAMPPost limits it to PHP packages.",
                    info.distribution, info.source
                )
            };
            muted(ui, &p, &intro);
            ui.spacing_mut().item_spacing.y = 0.0;
            let busy = app.php.busy.is_some();
            // (arguments of "lamppost php", what to say while it runs)
            let mut action: Option<(Vec<String>, String)> = None;
            let mut confirm = app.php.confirm.clone();

            // heading, buttons and margins take about 210 px of the window
            let max = (ui.ctx().content_rect().height() - 210.0).max(240.0);
            egui::ScrollArea::vertical().max_height(max).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                section(ui, &p, "INSTALLED");
                if app.php.loading && info.distribution.is_empty() {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        muted(ui, &p, "Looking at the installed versions…");
                    });
                }
                let default_tip = "Everything in htdocs without its own choice uses this version";
                if !info.distribution.is_empty() {
                    let is_default = info.default == "distribution";
                    php_row(ui, &p, 0, &info.distribution, &[("distribution", false)], is_default, |ui| {
                        if !is_default
                            && ui
                                .add_enabled(!busy, egui::Button::new("Make default").min_size(Vec2::new(110.0, 28.0)))
                                .on_hover_text(default_tip)
                                .clicked()
                        {
                            action = Some((
                                vec!["default".into(), "distribution".into()],
                                format!("Making PHP {} the default", info.distribution),
                            ));
                        }
                    });
                }
                for (index, version) in info.installed.iter().enumerate() {
                    let is_default = info.default == version.version;
                    let tags: &[(&str, bool)] =
                        if version.eol { &[("added", false), ("end of life", true)] } else { &[("added", false)] };
                    php_row(ui, &p, index + 1, &version.version, tags, is_default, |ui| {
                        let used = is_default || !version.folders.is_empty();
                        let why = if is_default {
                            "It is the default - make another version the default first"
                        } else {
                            "A folder uses it - choose another version for the folder first"
                        };
                        if ui
                            .add_enabled(!busy && !used, egui::Button::new("Remove").min_size(Vec2::new(80.0, 28.0)))
                            .on_hover_text(format!("Removes its packages{password}"))
                            .on_disabled_hover_text(if used { why } else { "" })
                            .clicked()
                        {
                            action = Some((
                                vec!["remove".into(), version.version.clone()],
                                format!("Removing PHP {}", version.version),
                            ));
                        }
                        if !is_default
                            && ui
                                .add_enabled(!busy, egui::Button::new("Make default").min_size(Vec2::new(110.0, 28.0)))
                                .on_hover_text(default_tip)
                                .clicked()
                        {
                            action = Some((
                                vec!["default".into(), version.version.clone()],
                                format!("Making PHP {} the default", version.version),
                            ));
                        }
                        let folders = match version.folders.len() {
                            0 => String::new(),
                            1 => "1 folder".into(),
                            n => format!("{n} folders"),
                        };
                        // its PHP-FPM only runs while Apache does and something uses it
                        let usage = match (version.running, folders.is_empty()) {
                            (true, true) => "running".to_string(),
                            (true, false) => format!("running · {folders}"),
                            (false, _) => folders,
                        };
                        ui.label(RichText::new(usage).size(12.0).color(p.muted));
                    });
                }

                if !info.installed.is_empty() {
                    section(ui, &p, "FOLDERS IN HTDOCS");
                    let follow = format!("Default (PHP {})", info.number(&info.default));
                    let folders = info.folders();
                    if folders.is_empty() {
                        ui.add_space(8.0);
                        muted(ui, &p, "No folders in htdocs yet. LAMPPost's own pages always use the distribution's PHP.");
                    }
                    for (index, folder) in folders.iter().enumerate() {
                        let (row, _) =
                            ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), egui::Sense::hover());
                        if index > 0 {
                            let line = egui::Rect::from_min_size(row.left_top(), Vec2::new(row.width(), 1.0));
                            ui.painter().rect_filled(line, 0.0, p.border);
                        }
                        let mut line = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(row.shrink2(Vec2::new(10.0, 0.0)))
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        line.add(
                            egui::Label::new(RichText::new(folder).font(FontId::monospace(13.0)).color(p.text)).truncate(),
                        );
                        line.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let current = info.choice(folder).unwrap_or("default").to_string();
                            let mut chosen = current.clone();
                            let label = |choice: &str| match choice {
                                "default" => follow.clone(),
                                "distribution" => format!("PHP {} (distribution)", info.distribution),
                                version => format!("PHP {version}"),
                            };
                            // a slot of the box's own height, so it sits on the row's centre line
                            // (the box places itself from the top of what it is given)
                            let (slot, _) = ui.allocate_exact_size(Vec2::new(228.0, 32.0), egui::Sense::hover());
                            let mut ui = ui
                                .new_child(egui::UiBuilder::new().max_rect(slot).layout(Layout::top_down(Align::Max)));
                            if busy {
                                ui.disable();
                            }
                            egui::ComboBox::from_id_salt(("php-folder", folder))
                                .width(210.0)
                                .selected_text(label(&current))
                                .show_ui(&mut ui, |ui| {
                                    ui.selectable_value(&mut chosen, "default".to_string(), label("default"));
                                    if info.default != "distribution" {
                                        ui.selectable_value(&mut chosen, "distribution".to_string(), label("distribution"));
                                    }
                                    for version in &info.installed {
                                        if version.version != info.default {
                                            ui.selectable_value(&mut chosen, version.version.clone(), label(&version.version));
                                        }
                                    }
                                });
                            if chosen != current {
                                // choosing the default takes the folder's own entry away
                                let version = if chosen == "default" { info.default.clone() } else { chosen };
                                action = Some((
                                    vec!["use".into(), version.clone(), "--folder".into(), folder.clone()],
                                    format!("Setting {folder} to PHP {}", info.number(&version)),
                                ));
                            }
                        });
                    }
                }

                if !info.source.is_empty() && !info.available.is_empty() {
                    section(ui, &p, "CAN BE ADDED");
                    for (index, (version, eol)) in info.available.iter().enumerate() {
                        let tags: &[(&str, bool)] = if *eol { &[("end of life", true)] } else { &[] };
                        php_row(ui, &p, index, version, tags, false, |ui| {
                            let tip = format!("Installs it from {}{password}", info.source);
                            if ui
                                .add_enabled(!busy, egui::Button::new("Add").min_size(Vec2::new(80.0, 28.0)))
                                .on_hover_text(tip)
                                .clicked()
                            {
                                if info.source_added {
                                    action = Some((
                                        vec!["add".into(), version.clone(), "--yes".into()],
                                        format!("Installing PHP {version}"),
                                    ));
                                } else {
                                    confirm = Some(version.clone());
                                }
                            }
                        });
                        // the first added version brings a package source: ask
                        if confirm.as_deref() == Some(version.as_str()) {
                            ui.add_space(4.0);
                            note_box(
                                ui,
                                &p,
                                look,
                                &format!(
                                    "PHP {version} is not in your distribution. Adding it also adds {} to your \
                                     system's package sources - limited to PHP packages that install next to your \
                                     distribution's PHP. Removing the last added version takes the source away again.",
                                    info.source
                                ),
                            );
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if filled_button(ui, &p, look, "Add source and install", p.accent_btn, 190.0).clicked() {
                                    action = Some((
                                        vec!["add".into(), version.clone(), "--yes".into()],
                                        format!("Installing PHP {version}"),
                                    ));
                                    confirm = None;
                                }
                                if plain_button(ui, "Cancel", 90.0).clicked() {
                                    confirm = None;
                                }
                            });
                            ui.add_space(6.0);
                        }
                    }
                }
            });
            error_box(ui, &p, look, &app.php.error);

            app.php.confirm = confirm;
            if let Some((args, doing)) = action {
                app.php_run(args, Some(doing));
            }
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if plain_button(ui, "Close", 90.0).clicked() {
                    app.dialog = Dialog::None;
                }
                if let Some(doing) = &app.php.busy {
                    ui.spinner();
                    muted(ui, &p, &format!("{doing}…"));
                }
            });
        });
    }
}

/// One version: its number, tags (text, is a warning), and what `right` adds.
fn php_row(
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    index: usize,
    version: &str,
    tags: &[(&str, bool)],
    default: bool,
    right: impl FnOnce(&mut egui::Ui),
) {
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), egui::Sense::hover());
    if index > 0 {
        let line = egui::Rect::from_min_size(row.left_top(), Vec2::new(row.width(), 1.0));
        ui.painter().rect_filled(line, 0.0, p.border);
    }
    let mut line = ui.new_child(
        egui::UiBuilder::new().max_rect(row.shrink2(Vec2::new(10.0, 0.0))).layout(Layout::left_to_right(Align::Center)),
    );
    line.spacing_mut().item_spacing.x = 8.0;
    cell(&mut line, 56.0, false, |ui| {
        ui.label(RichText::new(version).font(FontId::new(14.0, theme::semibold())).color(p.text));
    });
    for (text, warning) in tags {
        if *warning {
            tag(&mut line, text, p.red, p.red_soft)
                .on_hover_text("php.net no longer fixes security problems in this version");
        } else {
            tag(&mut line, text, p.muted, p.card_alt);
        }
    }
    if default {
        tag(&mut line, "default", p.accent, p.accent_soft);
    }
    line.with_layout(Layout::right_to_left(Align::Center), right);
}
