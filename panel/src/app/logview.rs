//! The log viewer: every log of the modules, database instances and apps in
//! one dialog, following live. "lamppost logs" does the reading (see
//! logs.rs); this is the list on the left and the lines on the right.
use super::{App, Dialog, Msg};
use crate::logs::{self, Follower, Level, Source};
use crate::widgets::{error_box, heading, muted, plain_button, segmented, tag};
use crate::{cli, theme};
use eframe::egui::{self, Align, FontId, Layout, RichText, Vec2};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// Lines kept in the window; older ones are still in the file.
const KEEP: usize = 5000;
/// Lines asked for when a log is opened.
const START: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Show {
    All,
    Warnings,
    Errors,
}

pub struct LogView {
    sources: Vec<Source>,
    loading: bool,
    selected: String,
    /// open the log with this file once the list is there
    want: Option<PathBuf>,
    follower: Option<Follower>,
    /// which follower a batch of lines belongs to
    generation: u64,
    lines: VecDeque<(Level, String)>,
    filter: String,
    show: Show,
    paused: bool,
    error: String,
    /// the lines that pass the filters, and what they were worked out for
    shown: Vec<usize>,
    shown_for: (u64, String, Show),
    /// counts every change of `lines`
    version: u64,
}

impl LogView {
    pub fn new() -> LogView {
        LogView {
            sources: Vec::new(),
            loading: false,
            selected: String::new(),
            want: None,
            follower: None,
            generation: 0,
            lines: VecDeque::new(),
            filter: String::new(),
            show: Show::All,
            paused: false,
            error: String::new(),
            shown: Vec::new(),
            shown_for: (u64::MAX, String::new(), Show::All),
            version: 0,
        }
    }

    /// Ends the tool that follows the log (the dialog was closed).
    pub fn stop(&mut self) {
        if self.follower.take().is_some() {
            self.generation += 1;
        }
    }

    fn filtered(&mut self) {
        let key = (self.version, self.filter.to_lowercase(), self.show);
        if key == self.shown_for {
            return;
        }
        let needle = &key.1;
        self.shown = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, (level, text))| {
                let wanted = match (self.show, level) {
                    (_, Level::Note) | (Show::All, _) => true,
                    (Show::Warnings, level) => matches!(level, Level::Warn | Level::Error),
                    (Show::Errors, level) => *level == Level::Error,
                };
                wanted && (needle.is_empty() || *level == Level::Note || text.to_lowercase().contains(needle))
            })
            .map(|(index, _)| index)
            .collect();
        self.shown_for = key;
    }
}

impl App {
    /// Opens the viewer; with a file, on the log that is this file.
    pub(super) fn open_log_viewer(&mut self, file: Option<&Path>) {
        // "catalina.*.log" in a menu means the newest of them
        self.logview.want = file.map(|f| cli::resolve_glob(f).unwrap_or_else(|| f.to_path_buf()));
        self.logview.loading = true;
        self.logview.error.clear();
        self.dialog = Dialog::Logs;
        let tx = self.tx.clone();
        cli::run_lamppost(vec!["logs".into(), "--list".into(), "--ini".into()], move |code, output| {
            let _ = tx.send(Msg::LogList { code, output });
            crate::wake_ui();
        });
    }

    pub(super) fn log_list(&mut self, code: i32, output: String) {
        self.logview.loading = false;
        if code != 0 {
            self.logview.error = output.trim().to_string();
            return;
        }
        self.logview.sources = logs::parse_list(&output);
        if self.dialog != Dialog::Logs {
            return;
        }
        let view = &self.logview;
        let by_file = view.want.as_ref().and_then(|file| view.sources.iter().find(|s| &s.path == file));
        let again = view.sources.iter().find(|s| s.id == view.selected);
        let first = view.sources.iter().find(|s| s.exists).or(view.sources.first());
        if let Some(id) = by_file.or(again).or(first).map(|s| s.id.clone()) {
            self.select_log(&id);
        }
        self.logview.want = None;
    }

    fn select_log(&mut self, id: &str) {
        let view = &mut self.logview;
        view.follower = None; // ends the tool on the old log first
        view.generation += 1;
        view.selected = id.to_string();
        view.lines.clear();
        view.version += 1;
        view.error.clear();
        let (tx, generation) = (self.tx.clone(), view.generation);
        match Follower::start(id, START, move |lines| {
            let _ = tx.send(Msg::LogLines { generation, lines });
            crate::wake_ui();
        }) {
            Ok(mut follower) => {
                follower.hold(view.paused);
                view.follower = Some(follower);
            }
            Err(e) => view.error = format!("Could not run \"lamppost logs\": {e}"),
        }
    }

    pub(super) fn log_lines(&mut self, generation: u64, lines: Vec<(Level, String)>) {
        let view = &mut self.logview;
        if generation != view.generation {
            return; // from a log that is not shown any more
        }
        view.lines.extend(lines);
        while view.lines.len() > KEEP {
            view.lines.pop_front();
        }
        view.version += 1;
    }

    pub(super) fn log_dialog(&mut self, ctx: &egui::Context) {
        // the tool rests while the view is paused or nobody can see it
        let minimized = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        let hold = self.logview.paused || minimized;
        if let Some(follower) = &mut self.logview.follower {
            follower.hold(hold);
        }

        let window = ctx.content_rect();
        let width = (window.width() - 70.0).clamp(620.0, 1200.0);
        let height = (window.height() - 190.0).max(260.0);
        self.modal(ctx, "logs", width, |app, ui| {
            let (p, look) = (app.palette, app.look);
            let current = app.logview.sources.iter().find(|s| s.id == app.logview.selected).cloned();
            heading(ui, &p, "Logs");
            ui.add_space(6.0);
            let mut choose: Option<String> = None;
            let mut open_file: Option<PathBuf> = None;

            ui.horizontal_top(|ui| {
                // ------------------------------------------------ the logs
                ui.allocate_ui_with_layout(Vec2::new(200.0, height), Layout::top_down(Align::Min), |ui| {
                    egui::ScrollArea::vertical().id_salt("log-sources").auto_shrink([false, false]).show(ui, |ui| {
                        // rows as wide as the list, their text at the left
                        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if app.logview.loading && app.logview.sources.is_empty() {
                            ui.spinner();
                        }
                        let mut group = "";
                        for source in &app.logview.sources {
                            if source.group != group {
                                group = &source.group;
                                ui.add_space(6.0);
                                ui.label(RichText::new(group.to_uppercase()).size(10.5).color(p.muted));
                            }
                            let chosen = source.id == app.logview.selected;
                            let color = if chosen { p.accent } else if source.exists { p.text } else { p.faint };
                            let row = ui
                                .add(
                                    egui::Button::selectable(chosen, RichText::new(&source.label).size(13.0).color(color))
                                        .min_size(Vec2::new(0.0, 26.0))
                                        .truncate(),
                                )
                                .on_hover_text(if source.exists {
                                    source.path.display().to_string()
                                } else {
                                    format!("{} - nothing written yet", source.path.display())
                                });
                            if row.clicked() && !chosen {
                                choose = Some(source.id.clone());
                            }
                        }
                        });
                    });
                });
                ui.add_space(6.0);

                // ----------------------------------------------- the lines
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width(), 30.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.logview.filter)
                                        .hint_text("Filter")
                                        .desired_width(170.0),
                                )
                                .on_hover_text("Only lines with this text");
                                segmented(
                                    ui,
                                    &p,
                                    &mut app.logview.show,
                                    &[(Show::All, "All"), (Show::Warnings, "Warnings"), (Show::Errors, "Errors")],
                                    true,
                                );
                                let label = if app.logview.paused { "Resume" } else { "Pause" };
                                if plain_button(ui, label, 80.0)
                                    .on_hover_text("While paused the log is not looked at; Resume shows what came meanwhile")
                                    .clicked()
                                {
                                    app.logview.paused = !app.logview.paused;
                                }
                                if plain_button(ui, "Clear", 70.0)
                                    .on_hover_text("Empties this view. The log file is not changed.")
                                    .clicked()
                                {
                                    app.logview.lines.clear();
                                    app.logview.version += 1;
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if let Some(source) = &current
                                        && ui
                                            .add_enabled(source.exists, egui::Button::new("Open in editor").min_size(Vec2::new(120.0, 28.0)))
                                            .on_hover_text(source.path.display().to_string())
                                            .clicked()
                                    {
                                        open_file = Some(source.path.clone());
                                    }
                                });
                            },
                        );
                        ui.add_space(6.0);

                        app.logview.filtered();
                        let view = &app.logview;
                        let font = FontId::monospace(12.5);
                        let row_height = ui.fonts_mut(|f| f.row_height(&font));
                        egui::Frame::new()
                            .fill(p.card_alt)
                            .corner_radius(egui::CornerRadius::same(if look == crate::settings::Look::Classic { 2 } else { 8 }))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                // (before show_rows: it works out the height of all rows from this)
                                ui.spacing_mut().item_spacing.y = 2.0;
                                egui::ScrollArea::both()
                                    .id_salt("log-lines")
                                    .auto_shrink([false, false])
                                    .stick_to_bottom(true)
                                    // one empty row at the end: the newest line stays
                                    // clear of the horizontal scroll bar
                                    .show_rows(ui, row_height, view.shown.len() + 1, |ui, rows| {
                                        for index in rows {
                                            let Some(&at) = view.shown.get(index) else {
                                                ui.label("");
                                                continue;
                                            };
                                            let (level, text) = &view.lines[at];
                                            let line = match level {
                                                Level::Error => RichText::new(text).color(p.red),
                                                Level::Warn => RichText::new(text).color(p.accent),
                                                Level::Info => RichText::new(text).color(p.text),
                                                Level::Note => RichText::new(format!("— {text} —")).color(p.muted).italics(),
                                            };
                                            ui.add(egui::Label::new(line.font(font.clone())).extend());
                                        }
                                    });
                            });
                    },
                );
            });
            error_box(ui, &p, look, &app.logview.error);

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let view = &app.logview;
                if view.paused {
                    tag(ui, "paused", p.accent, p.accent_soft);
                }
                let (all, shown) = (view.lines.len(), view.shown.len());
                let count = if all == shown { format!("{all} lines") } else { format!("{shown} of {all} lines") };
                let what = match &current {
                    Some(source) if !source.exists && all == 0 => "nothing written to this log yet".to_string(),
                    Some(_) if all >= KEEP => format!("the last {count} - older ones are in the file"),
                    Some(_) => count,
                    None => String::new(),
                };
                muted(ui, &p, &what);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if plain_button(ui, "Close", 90.0).clicked() {
                        app.dialog = Dialog::None;
                    }
                    if let Some(source) = &current {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("lamppost logs {} -f", source.id))
                                    .font(FontId::new(12.0, theme::semibold()))
                                    .color(p.faint),
                            )
                            .truncate(),
                        )
                        .on_hover_text("The same in a terminal");
                    }
                });
            });

            if let Some(id) = choose {
                app.select_log(&id);
            }
            if let Some(file) = open_file {
                app.open_entry(&file);
            }
        });
    }
}
