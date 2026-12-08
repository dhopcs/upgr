//! The window chrome around every page: sidebar, header, status bar and dialogs.

use egui::{Align, Frame, Id, Layout, Margin, Modal, RichText, Ui, ViewportCommand};

use crate::config::Color;
use crate::gui::app::{Action, App, Request};
use crate::gui::icons;
use crate::gui::jobs::Job;
use crate::gui::state::View;
use crate::gui::theme::rgb;
use crate::gui::widgets::{self, Weight, muted};
use crate::human::plural;
use crate::icon;
use crate::manager::OpKind;

impl App {
    pub(in crate::gui) fn sidebar(&mut self, ui: &mut Ui) {
        // The logo and footer line up with the icons inside the nav buttons.
        let inset = ui.spacing().button_padding.x;
        ui.horizontal(|ui| {
            logo(ui, inset, self.palette.accent);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("upgr").size(18.0).semibold());
                ui.label(muted("packages, everywhere").small());
            });
        });
        ui.add_space(14.0);
        let updates = self.update_count();
        let running = self
            .tasks
            .jobs
            .iter()
            .filter(|job| job.is_running())
            .count();
        for view in View::ALL {
            let badge = match view {
                View::Updates if updates > 0 => updates.to_string(),
                View::Activity if running > 0 => running.to_string(),
                _ => String::new(),
            };
            let label = format!("{}   {}", view.icon(), view.label());
            let button = egui::Button::selectable(self.view == view, label)
                .right_text(RichText::new(badge).small().semibold())
                .min_size(egui::vec2(ui.available_width(), 32.0));
            if ui.add(button).clicked() {
                self.actions.push(Action::Navigate(view));
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            let active = self
                .engine
                .managers()
                .iter()
                .filter(|m| self.engine.is_active(m.as_ref()))
                .count();
            // As tall as the status bar's row, so the two lines of text sit level.
            let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(inset);
                ui.label(muted(format!("{} active", plural(active, "source"))).small());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(inset);
                    ui.label(muted(concat!("v", env!("CARGO_PKG_VERSION"))).small());
                });
            });
        });
    }

    pub(in crate::gui) fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.heading(RichText::new(self.view.label()).semibold());
                ui.label(muted(self.view.subtitle()));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let targets: Vec<String> = self
                    .engine
                    .targets(OpKind::Upgrade)
                    .iter()
                    .map(|m| m.meta().id.clone())
                    .collect();
                let busy = self.tasks.jobs.iter().any(Job::is_running);
                let update = ui.add_enabled_ui(!targets.is_empty() && !busy, |ui| {
                    widgets::primary(
                        ui,
                        &self.palette,
                        &format!("{}  Update everything", icons::UPGRADE),
                    )
                });
                let tooltip = if busy {
                    "Wait for the running task to finish"
                } else {
                    "Upgrade every enabled source, one after another"
                };
                if update.inner.on_hover_text(tooltip).clicked() {
                    self.actions.push(Action::Request(Request::upgrade(
                        targets,
                        "Update everything".into(),
                    )));
                }
                let checking = self.any_loading(OpKind::Updates);
                if ui
                    .add_enabled(
                        !checking,
                        egui::Button::new(format!("{}  Check for updates", icons::UPDATES)),
                    )
                    .on_hover_text("F5")
                    .clicked()
                {
                    self.actions.push(Action::CheckUpdates);
                }
            });
        });
        ui.add_space(10.0);
    }

    pub(in crate::gui) fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let running = self.tasks.jobs.iter().rev().find(|job| job.is_running());
            if let Some(job) = running {
                widgets::spinner(ui);
                let progress = format!("{} of {}", job.completed() + 1, job.steps.len());
                let text = match job.current() {
                    Some((_, step)) if job.steps.len() > 1 => {
                        format!("{}: {} ({progress})", job.title, step.name)
                    }
                    _ => job.title.clone(),
                };
                ui.label(text);
                if ui.link("Show progress").clicked() {
                    self.actions.push(Action::ShowJob(job.id, None));
                }
            }
            if let Some(notice) = &self.notice {
                if running.is_some() {
                    ui.separator();
                }
                let color = if notice.error {
                    self.palette.danger
                } else {
                    self.palette.muted
                };
                ui.label(RichText::new(&notice.text).color(rgb(color)));
                if let Some(job) = notice.job
                    && ui.link("See what happened").clicked()
                {
                    self.actions.push(Action::ShowJob(job, None));
                }
            } else if running.is_none() {
                ui.label(muted("Ready"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(escalator) = self.engine.runner().escalator() {
                    ui.label(muted(format!("root via {escalator}")).small())
                        .on_hover_text("How commands that need administrator rights are run");
                }
            });
        });
    }

    pub(in crate::gui) fn confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(confirm) = &self.confirm else { return };
        let palette = self.palette;
        let response = dialog(ctx, Id::unique("confirm")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading(RichText::new(&confirm.title).semibold());
            ui.label(muted(
                "These commands will run. You may be asked for your password.",
            ));
            ui.add_space(6.0);
            Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .corner_radius(ui.visuals().window_corner_radius)
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for command in &confirm.commands {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("$ {command}")).monospace(),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                });
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = if confirm.danger {
                    widgets::danger(ui, &palette, confirm.verb)
                } else {
                    widgets::primary(ui, &palette, confirm.verb)
                };
                if button.clicked() {
                    self.actions.push(Action::Confirm);
                }
                if ui.button("Cancel").clicked() {
                    self.actions.push(Action::Dismiss);
                }
            });
        });
        if response.should_close() {
            self.actions.push(Action::Dismiss);
        }
    }

    /// Keeps the window open while a task runs unless the user insists: closing
    /// it cuts the task's output pipe, which can kill a package manager mid-transaction.
    pub(in crate::gui) fn guard_close(&mut self, ctx: &egui::Context) {
        let running = self.tasks.jobs.iter().any(Job::is_running);
        if ctx.input(|i| i.viewport().close_requested()) && running && !self.quit.anyway {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.quit.prompt = true;
        }
        if !self.quit.prompt {
            return;
        }
        let palette = self.palette;
        let response = dialog(ctx, Id::unique("quit")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading(RichText::new("A task is still running").semibold());
            ui.label(muted(
                "Closing now interrupts it, which can leave packages half-installed.",
            ));
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::danger(ui, &palette, "Quit anyway").clicked() {
                    self.quit.anyway = true;
                    self.quit.prompt = false;
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
                if widgets::primary(ui, &palette, "Keep open").clicked() {
                    self.quit.prompt = false;
                }
            });
        });
        if response.should_close() || !running {
            self.quit.prompt = false;
        }
    }
}

/// A modal with room to breathe: egui's default uses the tight popup margin.
fn dialog(ctx: &egui::Context, id: Id) -> Modal {
    Modal::new(id).frame(Frame::popup(&ctx.global_style()).inner_margin(Margin::same(20)))
}

/// upgr's box, in the theme's accent with the right side in shade. Its left
/// edge lines up with the nav icons, `inset` from the sidebar's edge.
fn logo(ui: &mut Ui, inset: f32, accent: Color) {
    const SIZE: f32 = 30.0;
    let scale = SIZE / icon::VIEWBOX;
    ui.add_space(inset - icon::LEFT[0].0 * scale);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(SIZE, SIZE), egui::Sense::hover());
    let lit = rgb(accent);
    let shade = rgb(accent.mix(Color::rgb(0, 0, 0), 0.2));
    for (face, fill) in [(icon::LEFT, lit), (icon::RIGHT, shade), (icon::LID, lit)] {
        let points = face
            .iter()
            .map(|&(x, y)| rect.min + egui::vec2(x, y) * scale)
            .collect();
        ui.painter().add(egui::Shape::convex_polygon(
            points,
            fill,
            egui::Stroke::NONE,
        ));
    }
}
