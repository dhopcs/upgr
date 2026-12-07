//! The landing page: update status, a card per source and a tile to add more.

use std::sync::Arc;

use egui::{Align, FontId, Layout, RichText, Sides, TextStyle, Ui};

use crate::config::Palette;
use crate::gui::app::{Action, App, NewSource, Request, SettingsTab};
use crate::gui::icons;
use crate::gui::jobs::{Step, StepStatus};
use crate::gui::state::{View, ago};
use crate::gui::theme::rgb;
use crate::gui::widgets::{self, Weight, muted};
use crate::human::plural;
use crate::manager::{Manager, OpKind};

/// The newest finished result for one source, and where to find it.
struct LastRun<'a> {
    job: u64,
    index: usize,
    step: &'a Step,
}

impl App {
    pub(in crate::gui) fn overview(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                self.status_card(ui);
                let managers = self.engine.managers().to_vec();
                let (active, rest): (Vec<_>, Vec<_>) = managers
                    .into_iter()
                    .partition(|m| self.engine.is_active(m.as_ref()));
                widgets::section(ui, &format!("Your sources · {}", active.len()));
                let height = card_height(ui);
                widgets::tiles(ui, 260.0, height, active.len() + 1, |ui, index, _| {
                    if let Some(manager) = active.get(index) {
                        self.source_card(ui, manager);
                    } else if widgets::add_tile(
                        ui,
                        &self.palette,
                        "Add a source",
                        "Any tool with a command line",
                    )
                    .clicked()
                    {
                        self.actions.push(Action::New(NewSource::Commands));
                    }
                });
                self.other_sources(ui, &rest);
            });
    }

    fn status_card(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let targets = self.engine.targets(OpKind::Updates);
        let checking: Vec<String> = targets
            .iter()
            .filter(|m| self.store.is_loading(OpKind::Updates, &m.meta().id))
            .map(|m| m.meta().name.clone())
            .collect();
        let with_updates = targets
            .iter()
            .filter(|m| {
                !self
                    .store
                    .packages(OpKind::Updates, &m.meta().id)
                    .is_empty()
            })
            .count();
        let total = self.update_count();
        let failed: Vec<String> = targets
            .iter()
            .filter(|m| self.store.error(OpKind::Updates, &m.meta().id).is_some())
            .map(|m| m.meta().name.clone())
            .collect();
        let (icon, color) = match (checking.is_empty(), total) {
            (false, _) => (icons::UPDATES, palette.muted),
            (true, 0) => (icons::OK, palette.success),
            (true, _) => (icons::UPGRADE, palette.accent),
        };
        let review = total > 0 && checking.is_empty();
        let (text_height, height) = status_heights(ui, !failed.is_empty());
        widgets::card(ui, &palette, |ui| {
            let width = ui.available_width();
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(
                egui::vec2(width, height),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if review && ui.button("Review updates").clicked() {
                        self.actions.push(Action::Navigate(View::Updates));
                    }
                    if width > 720.0 {
                        if review {
                            ui.add_space(16.0);
                        }
                        let checked = self.checked_at.map_or_else(|| "never".into(), ago);
                        metric(ui, "Last checked", &checked);
                        metric(ui, "Packages", &self.installed_total().to_string());
                        metric(ui, "Sources", &targets.len().to_string());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(RichText::new(icon).size(ICON_SIZE).color(rgb(color)));
                        ui.add_space(6.0);
                        let text = egui::vec2(ui.available_width(), text_height);
                        ui.allocate_ui_with_layout(text, Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = TEXT_GAP;
                            let title =
                                |text: String| RichText::new(text).size(TITLE_SIZE).semibold();
                            let (headline, detail) =
                                self.status_text(&checking, total, with_updates);
                            if checking.is_empty() {
                                ui.label(title(headline));
                            } else {
                                ui.horizontal(|ui| {
                                    ui.label(title(headline));
                                    widgets::spinner(ui);
                                });
                            }
                            ui.label(muted(detail));
                            if !failed.is_empty() {
                                let text = format!(
                                    "{} Couldn't check {}. Hover a source below for details.",
                                    icons::WARNING,
                                    failed.join(", ")
                                );
                                ui.label(RichText::new(text).small().color(rgb(palette.warning)));
                            }
                        });
                    });
                },
            );
            ui.add_space(4.0);
        });
    }

    /// The status card's headline and the line under it.
    fn status_text(
        &self,
        checking: &[String],
        total: usize,
        with_updates: usize,
    ) -> (String, String) {
        if !checking.is_empty() {
            (
                "Checking for updates…".into(),
                format!("Asking {}", checking.join(", ")),
            )
        } else if total > 0 {
            (
                format!("{} available", plural(total, "update")),
                format!("from {}", plural(with_updates, "source")),
            )
        } else if self.checked_at.is_some() {
            (
                "Everything is up to date".into(),
                "Nothing to install right now.".into(),
            )
        } else {
            (
                "Updates not checked yet".into(),
                "Press “Check for updates” to look for new versions.".into(),
            )
        }
    }

    fn installed_total(&self) -> usize {
        self.engine
            .targets(OpKind::Installed)
            .iter()
            .map(|m| self.store.packages(OpKind::Installed, &m.meta().id).len())
            .sum()
    }

    fn source_card(&mut self, ui: &mut Ui, manager: &Arc<dyn Manager>) {
        let palette = self.palette;
        let meta = manager.meta();
        let updates = self.store.count(OpKind::Updates, &meta.id).unwrap_or(0);
        let last = self.last_run(&meta.id);
        let size = ui.max_rect().size();
        let mut action = None;
        widgets::card(ui, &palette, |ui| {
            ui.set_min_size(size - egui::vec2(30.0, 30.0));
            ui.set_max_width(size.x - 30.0);
            Sides::new().show(
                ui,
                |ui| ui.label(RichText::new(&meta.name).semibold().size(15.0)),
                |ui| widgets::badge(ui, meta.category.label(), rgb(palette.muted)),
            );
            widgets::clamped(ui, muted(&meta.description).small(), 2);
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    if manager.supports(OpKind::Upgrade) {
                        let label = if updates > 0 {
                            format!("{}  Update", icons::UPGRADE)
                        } else {
                            "Update".to_owned()
                        };
                        let button = if updates > 0 {
                            widgets::primary(ui, &palette, &label)
                        } else {
                            ui.button(label)
                        };
                        if button
                            .on_hover_text(format!("Update everything from {}", meta.name))
                            .clicked()
                        {
                            action = Some(Action::Request(Request::upgrade(
                                vec![meta.id.clone()],
                                format!("Update {}", meta.name),
                            )));
                        }
                    }
                    if ui.button("Browse").clicked() {
                        action = Some(Action::Browse(meta.id.clone()));
                    }
                });
                if let Some(last) = &last {
                    last_run_line(ui, &palette, last, &mut action);
                }
                ui.horizontal(|ui| self.card_stats(ui, &meta.id, updates));
            });
        });
        self.actions.extend(action);
    }

    fn card_stats(&self, ui: &mut Ui, id: &str, updates: usize) {
        let palette = self.palette;
        match self.store.count(OpKind::Installed, id) {
            Some(count) => {
                ui.label(RichText::new(plural(count, "package")).small());
            }
            None if self.store.is_loading(OpKind::Installed, id) => {
                widgets::spinner(ui);
            }
            None => {
                ui.label(muted("—").small());
            }
        }
        if self.store.get(OpKind::Updates, id).is_none() {
            return;
        }
        ui.label(muted("·").small());
        if let Some(err) = self.store.error(OpKind::Updates, id) {
            ui.label(
                RichText::new(format!("{} couldn't check", icons::WARNING))
                    .small()
                    .color(rgb(palette.warning)),
            )
            .on_hover_text(err.tooltip());
        } else if self.store.is_loading(OpKind::Updates, id) {
            ui.label(muted("checking…").small());
        } else if updates > 0 {
            widgets::badge(ui, plural(updates, "update"), rgb(palette.accent));
        } else if self.store.count(OpKind::Updates, id).is_some() {
            ui.label(
                RichText::new("up to date")
                    .small()
                    .color(rgb(palette.success)),
            );
        }
    }

    /// The newest finished step for `id` across all tasks.
    fn last_run(&self, id: &str) -> Option<LastRun<'_>> {
        self.tasks.jobs.iter().rev().find_map(|job| {
            job.steps
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, step)| {
                    (step.manager == id
                        && matches!(step.status, StepStatus::Done | StepStatus::Failed(_)))
                    .then_some(LastRun {
                        job: job.id,
                        index,
                        step,
                    })
                })
        })
    }

    /// Turned-off and missing sources, listed compactly.
    fn other_sources(&mut self, ui: &mut Ui, rest: &[Arc<dyn Manager>]) {
        let (disabled, missing): (Vec<_>, Vec<_>) = rest.iter().partition(|m| m.is_available());
        let names = |list: &[&Arc<dyn Manager>]| {
            list.iter()
                .map(|m| m.meta().name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !disabled.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(muted(format!("Turned off: {}", names(&disabled))).small());
                if ui.link(RichText::new("Manage sources").small()).clicked() {
                    self.settings_page.tab = SettingsTab::Sources;
                    self.actions.push(Action::Navigate(View::Settings));
                }
            });
        }
        if !missing.is_empty() {
            ui.label(muted(format!("Not on this computer: {}", names(&missing))).small())
                .on_hover_text("Install one of these and it shows up here automatically.");
        }
    }
}

/// "Last update failed: …" or "Updated 5 min ago", linking to the task.
fn last_run_line(ui: &mut Ui, palette: &Palette, last: &LastRun<'_>, action: &mut Option<Action>) {
    let (text, color) = match &last.step.status {
        StepStatus::Failed(failure) => (
            format!(
                "{} Last run failed: {}",
                icons::WARNING,
                failure.diagnosis.summary
            ),
            palette.danger,
        ),
        _ => (
            format!("{} Last run successful", icons::OK),
            palette.success,
        ),
    };
    let response = ui.add(
        egui::Label::new(RichText::new(text).small().color(rgb(color)))
            .truncate()
            .sense(egui::Sense::click()),
    );
    if response
        .on_hover_text("Show what happened")
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        *action = Some(Action::ShowJob(last.job, Some(last.index)));
    }
}

/// Room for one [`metric`], wide enough for "12 min ago".
const METRIC_WIDTH: f32 = 96.0;

/// Space between the lines of the status card's text.
const TEXT_GAP: f32 = 3.0;

/// The status card's big icon and its title.
const ICON_SIZE: f32 = 34.0;
const TITLE_SIZE: f32 = 19.0;

/// A [`metric`]'s value.
const METRIC_SIZE: f32 = 18.0;

/// Height of one line of proportional text at `size` points.
fn font_height(ui: &Ui, size: f32) -> f32 {
    ui.ctx()
        .fonts_mut(|f| f.row_height(&FontId::proportional(size)))
}

/// The height of the status card's text, and of its row.
///
/// egui centers a block by the size it asks for, so every block in the row asks
/// for its real height and the row is as tall as the tallest of them.
fn status_heights(ui: &Ui, warning: bool) -> (f32, f32) {
    let warning = if warning {
        TEXT_GAP + ui.text_style_height(&TextStyle::Small)
    } else {
        0.0
    };
    let text =
        font_height(ui, TITLE_SIZE) + TEXT_GAP + ui.text_style_height(&TextStyle::Body) + warning;
    let row = text.max(font_height(ui, ICON_SIZE)).max(metric_height(ui));
    (text, row)
}

fn metric_height(ui: &Ui) -> f32 {
    ui.text_style_height(&TextStyle::Small) + font_height(ui, METRIC_SIZE)
}

/// A small labelled number for the status card.
fn metric(ui: &mut Ui, label: &str, value: &str) {
    let size = egui::vec2(METRIC_WIDTH, metric_height(ui));
    ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(muted(label).small());
        ui.label(RichText::new(value).size(METRIC_SIZE).semibold());
    });
}

/// Fits a source card: title, two lines of description, stats, last result and buttons.
fn card_height(ui: &Ui) -> f32 {
    let body = ui.text_style_height(&TextStyle::Body);
    let small = ui.text_style_height(&TextStyle::Small);
    let row = ui.spacing().interact_size.y.max(body);
    let gap = ui.spacing().item_spacing.y;
    28.0 + body + 4.0 * small + 2.0 * row + 5.0 * gap + 10.0
}
