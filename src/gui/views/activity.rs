//! The Activity page: each task as a checklist of sources, with plain-language
//! explanations of failures and the full output one click away.

use std::ops::Range;

use egui::{
    Align, ComboBox, Frame, Label, Layout, Margin, Panel, ProgressBar, RichText, ScrollArea, Sense,
    TextStyle, Ui, UiBuilder, vec2,
};

use crate::config::{Color, Palette};
use crate::exec::{Line, Stream};
use crate::gui::app::{Action, App};
use crate::gui::icons;
use crate::gui::jobs::{Job, JobStatus, Step, StepStatus};
use crate::gui::state::{ago, duration};
use crate::gui::theme::rgb;
use crate::gui::widgets::{self, Weight, muted};
use crate::human::plural;

/// One line of the combined output view.
enum LogRow<'a> {
    Header(&'a str),
    Command(&'a str),
    Output(&'a Line),
    Error(&'a str),
}

impl App {
    pub(in crate::gui) fn activity(&mut self, ui: &mut Ui) {
        if self.tasks.jobs.is_empty() {
            widgets::empty_state(
                ui,
                icons::ACTIVITY,
                "Nothing has run yet",
                "Updates, installs and removals show their progress and full output here.",
            );
            return;
        }
        let index = self
            .tasks
            .jobs
            .iter()
            .position(|job| Some(job.id) == self.tasks.selected_job)
            .unwrap_or(self.tasks.jobs.len() - 1);
        self.job_bar(ui, index);
        ui.add_space(8.0);
        summary_banner(ui, &self.palette, &self.tasks.jobs[index]);
        ui.add_space(10.0);
        Panel::left("steps")
            .resizable(true)
            .default_size(270.0)
            .size_range(200.0..=420.0)
            .frame(Frame::new().inner_margin(Margin {
                right: 12,
                ..Margin::ZERO
            }))
            .show(ui, |ui| self.step_list(ui, index));
        let palette = self.palette;
        let job = &self.tasks.jobs[index];
        if let Some(step) = self
            .tasks
            .selected_step
            .and_then(|step| job.steps.get(step))
        {
            step_detail(ui, &palette, step);
        } else {
            ui.label(RichText::new("All output").semibold().size(15.0));
            ui.add_space(4.0);
            let steps: Vec<&Step> = job.steps.iter().filter(|step| ran(step)).collect();
            let len = steps.iter().map(|step| step_len(step)).sum();
            log_view(ui, &palette, len, |range| combined_rows(&steps, range));
        }
    }

    /// Task picker, status and the task's actions.
    fn job_bar(&mut self, ui: &mut Ui, index: usize) {
        let palette = self.palette;
        ui.horizontal(|ui| {
            let job = &self.tasks.jobs[index];
            let (icon, color) = job_icon(job, &palette);
            if self.tasks.jobs.len() > 1 {
                let mut selected = job.id;
                ComboBox::from_id_salt("job")
                    .width(280.0)
                    .selected_text(RichText::new(format!("{icon}  {}", job.title)).semibold())
                    .show_ui(ui, |ui| {
                        for job in self.tasks.jobs.iter().rev() {
                            let (icon, _) = job_icon(job, &palette);
                            let when = job.ended_at().map_or_else(|| "running".into(), ago);
                            ui.selectable_value(
                                &mut selected,
                                job.id,
                                format!("{icon}  {}  ·  {when}", job.title),
                            );
                        }
                    });
                if selected != job.id {
                    self.actions.push(Action::ShowJob(selected, None));
                }
            } else {
                ui.label(RichText::new(&job.title).semibold().size(16.0));
            }
            let status = match job.status {
                JobStatus::Running => "running",
                JobStatus::Succeeded => "finished",
                JobStatus::Failed => "had problems",
                JobStatus::Cancelled => "stopped",
            };
            widgets::badge(ui, format!("{icon} {status}"), rgb(color));
            ui.label(muted(duration(job.elapsed())));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.job_actions(ui, index);
            });
        });
    }

    fn job_actions(&mut self, ui: &mut Ui, index: usize) {
        let palette = self.palette;
        let job = &self.tasks.jobs[index];
        if self.tasks.jobs.iter().any(|job| !job.is_running())
            && ui.button("Clear finished").clicked()
        {
            self.actions.push(Action::ClearFinished);
        }
        if ui
            .button(format!("{}  Copy output", icons::COPY))
            .on_hover_text("Copy every step's output, for a bug report or forum post")
            .clicked()
        {
            ui.ctx().copy_text(job.log_text());
        }
        if !job.is_running() {
            return;
        }
        if self.tasks.confirm_stop == Some(job.id) {
            if widgets::danger(ui, &palette, "Stop anyway").clicked() {
                self.actions.push(Action::Cancel(job.id));
            }
            if ui.button("Keep running").clicked() {
                self.tasks.confirm_stop = None;
            }
            ui.label(
                RichText::new("Stopping midway can leave packages half-installed.")
                    .color(rgb(palette.warning)),
            );
        } else if ui.button("Stop…").clicked() {
            self.tasks.confirm_stop = Some(job.id);
        }
    }

    /// "All output" plus one row per source.
    fn step_list(&mut self, ui: &mut Ui, index: usize) {
        let palette = self.palette;
        let job = &self.tasks.jobs[index];
        let mut clicked = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let lines: usize = job.steps.iter().map(|step| step.log.len()).sum();
            let all = format!("{} lines from {}", lines, plural(job.steps.len(), "source"));
            if step_row(
                ui,
                &palette,
                self.tasks.selected_step.is_none(),
                (icons::LIST, palette.muted),
                "All output",
                &all,
                palette.muted,
                "",
            ) {
                clicked = Some(None);
            }
            ui.add_space(2.0);
            for (i, step) in job.steps.iter().enumerate() {
                let (icon, color) = step_icon(&step.status, &palette);
                let (detail, detail_color) = step_summary(step, &palette);
                let time = step.elapsed().map(duration).unwrap_or_default();
                if step_row(
                    ui,
                    &palette,
                    self.tasks.selected_step == Some(i),
                    (icon, color),
                    &step.name,
                    &detail,
                    detail_color,
                    &time,
                ) {
                    clicked = Some(Some(i));
                }
            }
        });
        if let Some(step) = clicked {
            self.tasks.selected_step = step;
        }
    }
}

/// A one-line verdict on the whole task.
fn summary_banner(ui: &mut Ui, palette: &Palette, job: &Job) {
    let total = job.steps.len();
    let failures = job.failures();
    let (color, text) = match job.status {
        JobStatus::Running => {
            let done = job.completed();
            let current = job
                .current()
                .map_or_else(String::new, |(_, step)| format!(" · now: {}", step.name));
            ui.add(
                ProgressBar::new(done as f32 / total.max(1) as f32)
                    .desired_height(6.0)
                    .fill(rgb(palette.accent)),
            );
            ui.label(muted(format!("{done} of {total} done{current}")));
            return;
        }
        JobStatus::Succeeded if total > 1 => (
            palette.success,
            format!(
                "{} All {total} sources finished without problems.",
                icons::OK
            ),
        ),
        JobStatus::Succeeded => (palette.success, format!("{} Finished.", icons::OK)),
        JobStatus::Failed if total == 1 => (
            palette.danger,
            format!(
                "{} This didn't work. The explanation below says why and what to try.",
                icons::FAILED
            ),
        ),
        JobStatus::Failed => {
            let fine = job
                .steps
                .iter()
                .filter(|step| step.status == StepStatus::Done)
                .count();
            (
                palette.danger,
                format!(
                    "{} {failures} of {total} sources had problems. {} finished normally. \
                     Select a source to see what happened.",
                    icons::FAILED,
                    plural(fine, "other")
                ),
            )
        }
        JobStatus::Cancelled => {
            let skipped = job
                .steps
                .iter()
                .filter(|step| step.status == StepStatus::Skipped)
                .count();
            (
                palette.warning,
                format!(
                    "{} Stopped by you. {} didn't run.",
                    icons::STOPPED,
                    plural(skipped, "source")
                ),
            )
        }
    };
    widgets::tinted(ui, color, |ui| {
        ui.label(RichText::new(text).color(rgb(palette.text)));
    });
}

/// A selectable two-line row; returns whether it was clicked.
#[expect(clippy::too_many_arguments, reason = "a flat row of display values")]
fn step_row(
    ui: &mut Ui,
    palette: &Palette,
    selected: bool,
    (icon, icon_color): (&str, Color),
    title: &str,
    detail: &str,
    detail_color: Color,
    time: &str,
) -> bool {
    let height =
        ui.text_style_height(&TextStyle::Body) + ui.text_style_height(&TextStyle::Small) + 16.0;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let radius = ui.visuals().window_corner_radius;
    if selected {
        ui.painter()
            .rect_filled(rect, radius, rgb(palette.surface.mix(palette.accent, 0.22)));
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, rgb(palette.surface));
    }
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(10.0, 6.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    row.label(RichText::new(icon).size(16.0).color(rgb(icon_color)));
    row.add_space(4.0);
    row.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if !time.is_empty() {
            ui.label(muted(time).small());
        }
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add(Label::new(RichText::new(title).semibold()).truncate());
            ui.add(Label::new(RichText::new(detail).small().color(rgb(detail_color))).truncate());
        });
    });
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, title));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// One source's result: what happened, what to do, and its output.
fn step_detail(ui: &mut Ui, palette: &Palette, step: &Step) {
    let (icon, color) = step_icon(&step.status, palette);
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).size(18.0).color(rgb(color)));
        ui.label(RichText::new(&step.name).semibold().size(16.0));
        if let Some(elapsed) = step.elapsed() {
            ui.label(muted(duration(elapsed)));
        }
    });
    ui.add_space(4.0);
    match &step.status {
        StepStatus::Failed(failure) => {
            ScrollArea::vertical()
                .id_salt("explanation")
                .max_height(ui.available_height() * 0.55)
                .auto_shrink([false, true])
                .show(ui, |ui| widgets::explanation(ui, palette, failure));
        }
        StepStatus::Waiting => {
            ui.label(muted("Waiting for the sources before it to finish."));
        }
        StepStatus::Skipped => {
            ui.label(muted(
                "Didn't run, because the task was stopped before reaching it.",
            ));
        }
        StepStatus::Cancelled => {
            ui.label(RichText::new("Stopped while running.").color(rgb(palette.warning)));
        }
        StepStatus::Running | StepStatus::Done => {}
    }
    let commands = &step.commands;
    if !commands.is_empty() {
        ui.add_space(6.0);
        for command in commands {
            ui.add(Label::new(muted(format!("$ {command}")).monospace().small()).truncate())
                .on_hover_text(command);
        }
    }
    ui.add_space(6.0);
    if step.log.is_empty() {
        let text = match step.status {
            StepStatus::Running => "No output yet…",
            StepStatus::Waiting | StepStatus::Skipped => "",
            _ => "It printed nothing.",
        };
        ui.label(muted(text).small());
    } else {
        log_view(ui, palette, step.log.len(), |range| {
            step.log[range].iter().map(LogRow::Output).collect()
        });
    }
}

fn ran(step: &Step) -> bool {
    !matches!(step.status, StepStatus::Waiting | StepStatus::Skipped)
}

/// One step's part of the combined output: a header with the source's name,
/// its commands, its output and, if it failed, the error.
fn step_rows(step: &Step) -> impl Iterator<Item = LogRow<'_>> {
    let error = match &step.status {
        StepStatus::Failed(failure) => Some(LogRow::Error(&failure.error)),
        _ => None,
    };
    std::iter::once(LogRow::Header(&step.name))
        .chain(step.commands.iter().map(|command| LogRow::Command(command)))
        .chain(step.log.iter().map(LogRow::Output))
        .chain(error)
}

/// How many rows [`step_rows`] gives.
fn step_len(step: &Step) -> usize {
    1 + step.commands.len() + step.log.len() + usize::from(step.status.is_failure())
}

/// Rows `range` of every step's output, one after the other.
fn combined_rows<'a>(steps: &[&'a Step], range: Range<usize>) -> Vec<LogRow<'a>> {
    let mut skip = range.start;
    let mut rows = Vec::with_capacity(range.len());
    for step in steps {
        let len = step_len(step);
        if skip >= len {
            skip -= len;
            continue;
        }
        rows.extend(step_rows(step).skip(skip).take(range.len() - rows.len()));
        skip = 0;
        if rows.len() == range.len() {
            break;
        }
    }
    rows
}

/// Output in a terminal-like pane that follows new lines.
///
/// Only the rows in view are asked of `rows`, since a log can be tens of thousands of lines long.
fn log_view<'a>(
    ui: &mut Ui,
    palette: &Palette,
    len: usize,
    rows: impl FnOnce(Range<usize>) -> Vec<LogRow<'a>>,
) {
    Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(ui.visuals().window_corner_radius)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            let height = ui.text_style_height(&TextStyle::Monospace);
            ScrollArea::both()
                .auto_shrink(false)
                .stick_to_bottom(true)
                .show_rows(ui, height, len, |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for row in rows(range) {
                        let text = match row {
                            LogRow::Header(name) => RichText::new(format!("── {name} "))
                                .monospace()
                                .semibold()
                                .color(rgb(palette.text)),
                            LogRow::Command(command) => RichText::new(format!("$ {command}"))
                                .monospace()
                                .color(rgb(palette.accent)),
                            LogRow::Output(line) if line.stream == Stream::Stderr => {
                                RichText::new(&line.text)
                                    .monospace()
                                    .color(rgb(palette.warning.mix(palette.text, 0.4)))
                            }
                            LogRow::Output(line) => RichText::new(&line.text).monospace(),
                            LogRow::Error(error) => {
                                RichText::new(format!("{} {error}", icons::FAILED))
                                    .monospace()
                                    .color(rgb(palette.danger))
                            }
                        };
                        ui.add(Label::new(text).extend());
                    }
                });
        });
}

/// The second line of a step row.
fn step_summary(step: &Step, palette: &Palette) -> (String, Color) {
    match &step.status {
        StepStatus::Waiting => ("Waiting".into(), palette.muted),
        StepStatus::Running => (
            step.log
                .last()
                .map_or_else(|| "Starting…".into(), |line| line.text.trim().to_owned()),
            palette.accent,
        ),
        StepStatus::Done => ("Done".into(), palette.success),
        StepStatus::Failed(failure) => (failure.diagnosis.summary.clone(), palette.danger),
        StepStatus::Cancelled => ("Stopped".into(), palette.warning),
        StepStatus::Skipped => ("Didn't run".into(), palette.muted),
    }
}

fn step_icon(status: &StepStatus, palette: &Palette) -> (&'static str, Color) {
    match status {
        StepStatus::Waiting => (icons::WAITING, palette.muted),
        StepStatus::Running => (icons::UPDATES, palette.accent),
        StepStatus::Done => (icons::OK, palette.success),
        StepStatus::Failed(_) => (icons::FAILED, palette.danger),
        StepStatus::Cancelled => (icons::STOPPED, palette.warning),
        StepStatus::Skipped => (icons::SKIPPED, palette.muted),
    }
}

fn job_icon(job: &Job, palette: &Palette) -> (&'static str, Color) {
    match job.status {
        JobStatus::Running => (icons::UPDATES, palette.accent),
        JobStatus::Succeeded => (icons::OK, palette.success),
        JobStatus::Failed => (icons::FAILED, palette.danger),
        JobStatus::Cancelled => (icons::STOPPED, palette.warning),
    }
}
