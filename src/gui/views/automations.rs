//! The Automations page: running in the background, rules built from blocks, and recent automatic runs.
//!
//! Each rule is a card that reads as a sentence when closed and opens into
//! four rows of blocks: WHEN, FOR, IF and THEN. Edits go to the draft config
//! and are saved with the same bar as Settings.

use std::collections::BTreeMap;

use egui::{
    Align, AsIdSalt, ComboBox, DragValue, Frame, Grid, Id, Label, Layout, Margin, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui, vec2,
};
use jiff::{Timestamp, ZonedDateTime};

use crate::automation::{
    self, Action as Step, ClockTime, ConditionKind, Conditions, Day, Interval, Origin, Outcome,
    Rule, Scope, Source, TimeUnit, Trigger, TriggerKind,
};
use crate::config::{Color, Palette, unique_id};
use crate::gui::app::{Action, App};
use crate::gui::background::ServiceAction;
use crate::gui::icons;
use crate::gui::theme::rgb;
use crate::gui::widgets::{self, Weight, muted};
use crate::human;
use crate::manager::Category;
use crate::service;

/// Something to do to the list of rules once it is no longer borrowed.
enum Edit {
    Up(usize),
    Down(usize),
    Duplicate(usize),
    Remove(usize),
}

impl App {
    pub(in crate::gui) fn automations(&mut self, ui: &mut Ui) {
        self.save_bar(ui);
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(super::settings::FORM_WIDTH));
            self.background_card(ui);
            ui.add_space(6.0);
            self.rule_list(ui);
            ui.add_space(6.0);
            self.recent_runs(ui);
            ui.add_space(12.0);
        });
    }

    fn background_card(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let saved = self.config.background.enabled;
        let running = self.service.running;
        let paused = self.service.state.paused;
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (color, title, detail) = if !service::AVAILABLE {
                    (
                        palette.muted,
                        "Not available in this build",
                        "upgr was built without the `background` feature.".to_owned(),
                    )
                } else if running && paused {
                    (palette.warning, "Paused", "Automations are paused from the tray.".to_owned())
                } else if running {
                    (palette.success, "Running in the background", self.check_summary())
                } else if saved {
                    (palette.warning, "Not running", "It was closed from the tray, or hasn't started yet.".to_owned())
                } else {
                    (
                        palette.muted,
                        "Off",
                        "Automations only run while upgr runs in the background.".to_owned(),
                    )
                };
                let (dot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 5.0, rgb(color));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(title).semibold().size(15.0));
                    ui.label(muted(detail).small());
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !service::AVAILABLE {
                        return;
                    }
                    if running {
                        let label = if paused { "Resume" } else { "Pause" };
                        if ui.button(label).clicked() {
                            self.actions
                                .push(Action::Service(ServiceAction::Pause(!paused)));
                        }
                        if ui
                            .add_enabled(!paused, egui::Button::new(format!("{}  Check now", icons::UPDATES)))
                            .on_hover_text("Check for updates in the background; automations react to what's found")
                            .clicked()
                        {
                            self.actions.push(Action::Service(ServiceAction::CheckNow));
                        }
                    } else if saved && widgets::primary(ui, &palette, "Start now").clicked() {
                        self.actions.push(Action::Service(ServiceAction::Start));
                    }
                });
            });
            widgets::divider(ui, &palette);
            let background = &mut self.draft.background;
            ui.add_enabled_ui(service::AVAILABLE, |ui| {
                widgets::setting_row(
                    ui,
                    "Run in the background",
                    "Keeps an icon in the tray, checks for updates and runs the automations below, \
                     even after this window is closed.",
                    |ui| widgets::toggle(ui, &mut background.enabled),
                );
                ui.add_enabled_ui(background.enabled, |ui| {
                    widgets::divider(ui, &palette);
                    widgets::setting_row(
                        ui,
                        "Start when I log in",
                        "So updates are looked after without opening upgr first.",
                        |ui| widgets::toggle(ui, &mut background.start_at_login),
                    );
                    widgets::divider(ui, &palette);
                    widgets::setting_row(
                        ui,
                        "Show an icon in the tray",
                        "Without it upgr still works in the background; open the window from your app menu.",
                        |ui| widgets::toggle(ui, &mut background.tray),
                    );
                });
            });
            if self.draft.background != self.config.background {
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Save to apply")
                        .small()
                        .color(rgb(palette.warning)),
                );
            }
        });
    }

    /// "Last checked 2 h ago · 5 updates waiting".
    fn check_summary(&self) -> String {
        let state = &self.service.state;
        match state.last_check {
            None => "Hasn't checked for updates yet.".into(),
            Some(at) => {
                let pending = match state.pending_total() {
                    0 => "everything up to date".to_owned(),
                    n => format!("{} waiting", human::plural(n, "update")),
                };
                format!(
                    "Last checked {} · {pending}",
                    human::ago(Timestamp::now().duration_since(at))
                )
            }
        }
    }

    fn rule_list(&mut self, ui: &mut Ui) {
        // Like `widgets::section`, with buttons on the same line.
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Automations").size(15.0).semibold());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button(format!("{} New automation", icons::ADD), |ui| {
                    ui.set_min_width(300.0);
                    for template in automation::templates() {
                        let response = ui.add(
                            egui::Button::new(RichText::new(template.label).semibold())
                                .right_text(muted(template.help).small())
                                .frame(false),
                        );
                        if response.clicked() {
                            self.add_rule(template.rule);
                            ui.close();
                        }
                    }
                });
                if ui
                    .add_enabled(
                        !automation::are_default(&self.draft.automations),
                        egui::Button::new("Reset to defaults"),
                    )
                    .on_hover_text("Replace every automation with the defaults; Revert undoes it")
                    .clicked()
                {
                    self.draft.automations = automation::default_rules();
                    self.service.open = None;
                }
            });
        });
        ui.label(
            muted(
                "Rules run from top to bottom. “Every other source” is a catch-all: it covers what \
                 the rules above it, with the same kind of trigger, leave out.",
            )
            .small(),
        );
        ui.add_space(6.0);

        if self.draft.automations.is_empty() {
            widgets::empty_state(
                ui,
                icons::AUTOMATIONS,
                "No automations",
                "upgr won't notify you or do anything on its own. Add one, or reset to the defaults.",
            );
            return;
        }

        let sources = self.automation_sources();
        let names: BTreeMap<String, String> = self
            .engine
            .managers()
            .iter()
            .map(|m| (m.meta().id.clone(), m.meta().name.clone()))
            .collect();
        let now = ZonedDateTime::now();
        let mut edit = None;
        let count = self.draft.automations.len();
        for index in 0..count {
            if let Some(change) = self.rule_card(ui, index, &sources, &names, &now) {
                edit = Some(change);
            }
            ui.add_space(8.0);
        }
        let rules = &mut self.draft.automations;
        match edit {
            Some(Edit::Up(i)) if i > 0 => {
                rules.swap(i, i - 1);
                self.service.open = self.service.open.map(|o| swap_index(o, i, i - 1));
            }
            Some(Edit::Down(i)) if i + 1 < rules.len() => {
                rules.swap(i, i + 1);
                self.service.open = self.service.open.map(|o| swap_index(o, i, i + 1));
            }
            Some(Edit::Duplicate(i)) => {
                let mut copy = rules[i].clone();
                copy.id = unique_id(&copy.id, |id| rules.iter().any(|r| r.id == id));
                if !copy.name.is_empty() {
                    copy.name.push_str(" (copy)");
                }
                rules.insert(i + 1, copy);
                self.service.open = Some(i + 1);
            }
            Some(Edit::Remove(i)) => {
                rules.remove(i);
                self.service.open = None;
            }
            _ => {}
        }
    }

    /// Adds a rule from a template, ahead of any catch-all it would otherwise come after.
    fn add_rule(&mut self, mut rule: Rule) {
        let rules = &mut self.draft.automations;
        rule.id = unique_id(&rule.id, |id| rules.iter().any(|r| r.id == id));
        let position = if rule.scope == Scope::Others {
            rules.len()
        } else {
            rules
                .iter()
                .position(|r| r.scope == Scope::Others && r.same_family(&rule))
                .unwrap_or(rules.len())
        };
        rules.insert(position, rule);
        self.service.open = Some(position);
    }

    fn rule_card(
        &mut self,
        ui: &mut Ui,
        index: usize,
        sources: &[Source],
        names: &BTreeMap<String, String>,
        now: &ZonedDateTime,
    ) -> Option<Edit> {
        let palette = self.palette;
        let open = self.service.open == Some(index);
        let count = self.draft.automations.len();
        let name = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
        let covered: Vec<String> = automation::scope(&self.draft.automations, index, sources)
            .iter()
            .map(|s| s.name.clone())
            .collect();
        let draft = &self.draft.automations[index];
        // Only a rule as saved can run: the service only knows the saved config.
        let saved = self.config.automations.iter().any(|rule| rule == draft);
        let status = self.rule_status(draft, now);
        let can_run = self.service.running && saved;
        let mut edit = None;
        let mut toggle_open = false;
        let mut run = None;

        let rule = &mut self.draft.automations[index];
        let accent = if rule.enabled {
            palette.accent
        } else {
            palette.border
        };
        Frame::new()
            .fill(rgb(palette.surface))
            .stroke(Stroke::new(
                1.0,
                rgb(if open { accent } else { palette.border }),
            ))
            .corner_radius(ui.visuals().window_corner_radius)
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let (header_edit, header_open) = rule_header(ui, rule, index, count, open);
                edit = header_edit;
                toggle_open = header_open;
                let sentence = rule.describe(&name);
                if !rule.name.trim().is_empty() {
                    ui.add(Label::new(muted(sentence)).wrap());
                }
                status_line(ui, &status, rule.validate().err(), &palette);

                if open {
                    widgets::divider(ui, &palette);
                    rule_editor(ui, index, rule, &palette, names, &covered);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let hint = if !self.service.running {
                            "Start the background service to run automations"
                        } else if !can_run {
                            "Save first"
                        } else {
                            "Run the steps now, ignoring the trigger and conditions"
                        };
                        if ui
                            .add_enabled(
                                can_run,
                                egui::Button::new(format!("{}  Run now", icons::RUN)),
                            )
                            .on_hover_text(hint)
                            .on_disabled_hover_text(hint)
                            .clicked()
                        {
                            run = Some(rule.id.clone());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(muted(format!("id: {}", rule.id)).small())
                                .on_hover_text(
                                    "How the config file and `upgr automations` refer to this rule",
                                );
                        });
                    });
                }
            });
        if toggle_open {
            self.service.open = if open { None } else { Some(index) };
        }
        if let Some(rule) = run {
            self.actions.push(Action::Service(ServiceAction::Run(rule)));
        }
        edit
    }

    /// "Next in 3 h · last ran 2 days ago".
    fn rule_status(&self, rule: &Rule, now: &ZonedDateTime) -> String {
        let memory = self.service.state.rules.get(&rule.id);
        let last = memory.and_then(|m| m.last_run);
        let mut parts = Vec::new();
        if rule.enabled {
            match &rule.when {
                trigger if trigger.is_scheduled() => {
                    let armed = memory.map_or(now.timestamp(), |m| m.armed);
                    if let Some(next) = trigger.next_run(last, armed, now) {
                        parts.push(human::until(next.duration_since(now.timestamp())));
                    }
                }
                Trigger::Updates { .. } => parts.push("after each check".to_owned()),
                Trigger::Startup => parts.push("when upgr starts in the background".to_owned()),
                _ => parts.push("after matching tasks".to_owned()),
            }
        }
        if let Some(last) = last {
            parts.push(format!(
                "last ran {}",
                human::ago(now.timestamp().duration_since(last))
            ));
        }
        let mut text = parts.join(" · ");
        if let Some(first) = text.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        text
    }

    fn recent_runs(&mut self, ui: &mut Ui) {
        widgets::section(ui, "Recent automatic runs");
        let palette = self.palette;
        let runs = &self.service.state.runs;
        if runs.is_empty() {
            ui.label(muted("Nothing has run automatically yet."));
            return;
        }
        let mut open_log = None;
        widgets::card(ui, &palette, |ui| {
            ui.set_width(ui.available_width());
            for (shown, run) in runs.iter().rev().take(15).enumerate() {
                if shown > 0 {
                    widgets::divider(ui, &palette);
                }
                let (icon, color) = match run.outcome {
                    Outcome::Succeeded => (icons::OK, palette.success),
                    Outcome::Failed => (icons::FAILED, palette.danger),
                    Outcome::Stopped => (icons::STOPPED, palette.warning),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon).color(rgb(color)));
                    ui.label(RichText::new(&run.name).semibold());
                    ui.add(Label::new(muted(&run.summary)).truncate());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(log) = run.log.as_ref().filter(|log| log.exists())
                            && ui
                                .small_button("Log")
                                .on_hover_text(log.display().to_string())
                                .clicked()
                        {
                            open_log = Some(log.clone());
                        }
                        ui.label(
                            muted(human::ago(Timestamp::now().duration_since(run.at))).small(),
                        );
                    });
                });
                for problem in &run.problems {
                    ui.add(
                        Label::new(RichText::new(problem).small().color(rgb(palette.danger)))
                            .wrap(),
                    );
                }
            }
        });
        if let Some(log) = open_log {
            self.actions
                .push(Action::Service(ServiceAction::OpenLog(log)));
        }
    }
}

fn swap_index(open: usize, a: usize, b: usize) -> usize {
    if open == a {
        b
    } else if open == b {
        a
    } else {
        open
    }
}

/// On/off, title and the buttons that move, copy, delete or open a rule.
/// Returns an edit to the list and whether the card should open or close.
fn rule_header(
    ui: &mut Ui,
    rule: &mut Rule,
    index: usize,
    count: usize,
    open: bool,
) -> (Option<Edit>, bool) {
    let mut edit = None;
    let mut toggle_open = false;
    ui.horizontal(|ui| {
        widgets::toggle(ui, &mut rule.enabled).on_hover_text(if rule.enabled {
            "On"
        } else {
            "Off"
        });
        let title = RichText::new(rule.title()).semibold().size(15.0);
        let title = if rule.enabled { title } else { title.weak() };
        if ui
            .add(Label::new(title).truncate().sense(Sense::click()))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            toggle_open = true;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .small_button(icons::DELETE)
                .on_hover_text("Delete")
                .clicked()
            {
                edit = Some(Edit::Remove(index));
            }
            if ui
                .small_button(icons::DUPLICATE)
                .on_hover_text("Duplicate")
                .clicked()
            {
                edit = Some(Edit::Duplicate(index));
            }
            if ui
                .add_enabled(index + 1 < count, egui::Button::new(icons::DOWN).small())
                .on_hover_text("Move down")
                .clicked()
            {
                edit = Some(Edit::Down(index));
            }
            if ui
                .add_enabled(index > 0, egui::Button::new(icons::UP).small())
                .on_hover_text("Move up")
                .clicked()
            {
                edit = Some(Edit::Up(index));
            }
            if ui
                .small_button(if open { "Done" } else { "Edit" })
                .clicked()
            {
                toggle_open = true;
            }
        });
    });
    (edit, toggle_open)
}

/// When a rule runs next, and what's wrong with it; nothing if neither.
fn status_line(ui: &mut Ui, status: &str, problem: Option<String>, palette: &Palette) {
    if status.is_empty() && problem.is_none() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if !status.is_empty() {
            ui.label(
                RichText::new(format!("{} {status}", icons::CLOCK))
                    .small()
                    .weak(),
            );
        }
        if let Some(problem) = problem {
            ui.label(
                RichText::new(format!("{} {problem}", icons::WARNING))
                    .small()
                    .color(rgb(palette.danger)),
            );
        }
    });
}

/// The four rows of blocks: WHEN, FOR, IF and THEN.
fn rule_editor(
    ui: &mut Ui,
    index: usize,
    rule: &mut Rule,
    palette: &Palette,
    names: &BTreeMap<String, String>,
    covered: &[String],
) {
    Grid::new(("rule", index))
        .num_columns(2)
        .spacing(vec2(14.0, 12.0))
        .min_col_width(56.0)
        .show(ui, |ui| {
            ui.label(muted("Name").small());
            ui.add(
                TextEdit::singleline(&mut rule.name)
                    .hint_text("Optional; the sentence above is used otherwise")
                    .desired_width(f32::INFINITY),
            );
            ui.end_row();

            block_label(ui, "WHEN", palette.accent);
            ui.vertical(|ui| trigger_editor(ui, index, &mut rule.when));
            ui.end_row();

            block_label(ui, "FOR", palette.accent.mix(palette.success, 0.5));
            ui.vertical(|ui| scope_editor(ui, index, &mut rule.scope, names, covered));
            ui.end_row();

            block_label(ui, "IF", palette.warning);
            ui.vertical(|ui| {
                conditions_editor(ui, index, &rule.when, &mut rule.conditions, palette);
            });
            ui.end_row();

            block_label(ui, "THEN", palette.success);
            ui.vertical(|ui| steps_editor(ui, &rule.when, &mut rule.then, palette));
            ui.end_row();
        });
}

fn block_label(ui: &mut Ui, text: &str, color: Color) {
    ui.with_layout(Layout::top_down(Align::Min), |ui| {
        ui.add_space(4.0);
        widgets::badge(ui, text, rgb(color));
    });
}

fn trigger_editor(ui: &mut Ui, index: usize, trigger: &mut Trigger) {
    ui.horizontal_wrapped(|ui| {
        let mut kind = trigger.kind();
        ComboBox::from_id_salt(("trigger", index))
            .selected_text(kind.label())
            .width(170.0)
            .show_ui(ui, |ui| {
                for option in TriggerKind::ALL {
                    ui.selectable_value(&mut kind, option, option.label());
                }
            });
        if kind != trigger.kind() {
            *trigger = kind.default_trigger();
        }
        match trigger {
            Trigger::Updates { only_new } => {
                ui.checkbox(only_new, "Only updates it hasn't reacted to yet")
                    .on_hover_text("Off: react after every check while updates are waiting");
            }
            Trigger::Interval { every } => {
                let (mut count, mut unit) = every.split();
                ui.add(DragValue::new(&mut count).range(1..=999));
                ComboBox::from_id_salt(("unit", index))
                    .selected_text(unit.label())
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for option in TimeUnit::ALL {
                            ui.selectable_value(&mut unit, option, option.label());
                        }
                    });
                *every = Interval((count * unit.minutes()).max(automation::MIN_INTERVAL_MINUTES));
            }
            Trigger::Daily { at, days } => {
                ui.label("at");
                time_edit(ui, ("at", index), at);
                ui.label("on");
                day_chips(ui, days, true);
                if days.is_empty() {
                    ui.label(muted("every day").small());
                }
            }
            Trigger::Startup => {
                ui.label(muted("At login, or whenever the background service starts").small());
            }
            Trigger::Finished { outcome, by } => {
                ComboBox::from_id_salt(("by", index))
                    .selected_text(by.label())
                    .show_ui(ui, |ui| {
                        for option in Origin::ALL {
                            ui.selectable_value(by, option, option.label());
                        }
                    });
                ui.label("and");
                for option in Outcome::ALL {
                    let mut on = outcome.contains(&option);
                    if ui.selectable_label(on, option.label()).clicked() {
                        on = !on;
                        outcome.retain(|o| *o != option);
                        if on {
                            outcome.push(option);
                            outcome.sort();
                        }
                    }
                }
                if outcome.is_empty() {
                    ui.label(muted("any outcome").small());
                }
            }
        }
    });
}

fn scope_editor(
    ui: &mut Ui,
    index: usize,
    scope: &mut Scope,
    names: &BTreeMap<String, String>,
    covered: &[String],
) {
    let categories = [
        Category::System,
        Category::Apps,
        Category::Containers,
        Category::Dev,
        Category::Custom,
    ];
    let label = |scope: &Scope| match scope {
        Scope::All => "All sources".to_owned(),
        Scope::Others => "Every other source".to_owned(),
        Scope::Category(category) => format!("{} sources", category.label()),
        Scope::Sources(_) => "Sources I pick".to_owned(),
    };
    ui.horizontal_wrapped(|ui| {
        ComboBox::from_id_salt(("scope", index))
            .selected_text(label(scope))
            .width(170.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(scope, Scope::All, label(&Scope::All));
                ui.selectable_value(scope, Scope::Others, label(&Scope::Others))
                    .on_hover_text("A catch-all for sources no rule above covers");
                for category in categories {
                    let option = Scope::Category(category);
                    let text = label(&option);
                    ui.selectable_value(scope, option, text);
                }
                if ui
                    .selectable_label(matches!(scope, Scope::Sources(_)), "Sources I pick")
                    .clicked()
                    && !matches!(scope, Scope::Sources(_))
                {
                    *scope = Scope::Sources(Vec::new());
                }
            });
        if let Scope::Sources(ids) = scope {
            for (id, name) in names {
                let mut on = ids.contains(id);
                if ui.selectable_label(on, name).clicked() {
                    on = !on;
                    ids.retain(|other| other != id);
                    if on {
                        ids.push(id.clone());
                    }
                }
            }
        }
    });
    let text = if covered.is_empty() {
        "Covers no active source right now".to_owned()
    } else {
        format!("Covers {}", covered.join(", "))
    };
    ui.label(muted(text).small());
}

fn conditions_editor(
    ui: &mut Ui,
    index: usize,
    trigger: &Trigger,
    conditions: &mut Conditions,
    palette: &Palette,
) {
    let mut remove = None;
    for kind in conditions.kinds() {
        let allowed = kind.allowed(trigger);
        let tint = if allowed {
            palette.warning
        } else {
            palette.danger
        };
        Frame::new()
            .fill(rgb(tint).gamma_multiply(0.08))
            .stroke(Stroke::new(1.0, rgb(tint).gamma_multiply(0.4)))
            .corner_radius(ui.visuals().widgets.inactive.corner_radius)
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    condition_block(ui, (index, kind.label()), kind, conditions);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button(icons::CLOSE)
                            .on_hover_text("Remove")
                            .clicked()
                        {
                            remove = Some(kind);
                        }
                    });
                });
                if !allowed {
                    ui.label(
                        RichText::new("Only works when the trigger is “Updates are found”")
                            .small()
                            .color(rgb(palette.danger)),
                    );
                }
            })
            .response
            .on_hover_text(kind.help());
    }
    if let Some(kind) = remove {
        kind.clear(conditions);
    }
    let available: Vec<ConditionKind> = ConditionKind::ALL
        .into_iter()
        .filter(|kind| !kind.is_set(conditions) && kind.allowed(trigger))
        .collect();
    if available.is_empty() {
        return;
    }
    let label = if conditions.kinds().is_empty() {
        format!("{} Add a condition", icons::ADD)
    } else {
        format!("{} And…", icons::ADD)
    };
    ui.menu_button(label, |ui| {
        ui.set_min_width(320.0);
        for kind in available {
            let response = ui.add(
                egui::Button::new(kind.label())
                    .right_text(muted(kind.help()).small())
                    .frame(false),
            );
            if response.clicked() {
                kind.add(conditions);
                ui.close();
            }
        }
    });
    if conditions.kinds().is_empty() {
        ui.label(muted("No conditions: runs every time it's triggered").small());
    }
}

fn condition_block(ui: &mut Ui, salt: impl AsIdSalt, kind: ConditionKind, c: &mut Conditions) {
    let id = ui.make_persistent_id(salt);
    match kind {
        ConditionKind::Between => {
            let [mut from, mut to] = c.between.unwrap_or_default();
            ui.label("Between");
            time_edit(ui, id.with("from"), &mut from);
            ui.label("and");
            time_edit(ui, id.with("to"), &mut to);
            c.between = Some([from, to]);
        }
        ConditionKind::Days => {
            ui.label("On");
            day_chips(ui, &mut c.days, false);
        }
        ConditionKind::PluggedIn => {
            ui.label("Plugged in");
            ui.label(muted("(not running on battery)").small());
        }
        ConditionKind::Root => {
            let mut root = c.root.unwrap_or(false);
            ComboBox::from_id_salt(id)
                .selected_text(if root {
                    "Needs a password"
                } else {
                    "Doesn't need a password"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut root, false, "Doesn't need a password");
                    ui.selectable_value(&mut root, true, "Needs a password");
                });
            c.root = Some(root);
        }
        ConditionKind::MinUpdates => {
            let mut count = c.min_updates.unwrap_or(1);
            ui.label("At least");
            ui.add(DragValue::new(&mut count).range(1..=999));
            ui.label(if count == 1 { "update" } else { "updates" });
            c.min_updates = Some(count);
        }
        ConditionKind::Includes => {
            ui.label("Updates include any of");
            globs_edit(ui, id, &mut c.includes);
        }
        ConditionKind::Excludes => {
            ui.label("Updates include none of");
            globs_edit(ui, id, &mut c.excludes);
        }
        ConditionKind::Waited => {
            let mut days = c.waited_days.unwrap_or(1);
            ui.label("Updates have waited at least");
            ui.add(DragValue::new(&mut days).range(1..=365));
            ui.label(if days == 1 { "day" } else { "days" });
            c.waited_days = Some(days);
        }
    }
}

fn steps_editor(ui: &mut Ui, trigger: &Trigger, steps: &mut Vec<Step>, palette: &Palette) {
    let mut remove = None;
    let mut swap = None;
    let count = steps.len();
    for (position, step) in steps.iter_mut().enumerate() {
        let allowed = step.allowed(trigger);
        let tint = if allowed {
            palette.success
        } else {
            palette.danger
        };
        Frame::new()
            .fill(rgb(tint).gamma_multiply(0.08))
            .stroke(Stroke::new(1.0, rgb(tint).gamma_multiply(0.4)))
            .corner_radius(ui.visuals().widgets.inactive.corner_radius)
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}.", position + 1)).weak());
                    ui.label(RichText::new(step.label()).semibold())
                        .on_hover_text(step.help());
                    if let Step::Run(command) = step {
                        ui.add(
                            TextEdit::singleline(command)
                                .code_editor()
                                .hint_text("snapper create -d before-updates")
                                .desired_width((ui.available_width() - 90.0).max(120.0)),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button(icons::CLOSE)
                            .on_hover_text("Remove")
                            .clicked()
                        {
                            remove = Some(position);
                        }
                        if ui
                            .add_enabled(
                                position + 1 < count,
                                egui::Button::new(icons::DOWN).small(),
                            )
                            .clicked()
                        {
                            swap = Some((position, position + 1));
                        }
                        if ui
                            .add_enabled(position > 0, egui::Button::new(icons::UP).small())
                            .clicked()
                        {
                            swap = Some((position - 1, position));
                        }
                    });
                });
                if !allowed {
                    ui.label(
                        RichText::new("Can't be used with this trigger")
                            .small()
                            .color(rgb(palette.danger)),
                    );
                }
            });
    }
    if let Some(position) = remove {
        steps.remove(position);
    }
    if let Some((a, b)) = swap {
        steps.swap(a, b);
    }
    ui.menu_button(format!("{} Add a step", icons::ADD), |ui| {
        ui.set_min_width(340.0);
        for step in Step::palette().into_iter().filter(|s| s.allowed(trigger)) {
            let response = ui
                .add(
                    egui::Button::new(step.label())
                        .right_text(muted(short_help(&step)).small())
                        .frame(false),
                )
                .on_hover_text(step.help());
            if response.clicked() {
                steps.push(step);
                ui.close();
            }
        }
    });
    if matches!(trigger, Trigger::Finished { .. }) {
        ui.label(
            muted("Rules about finished tasks can notify, run a command or open upgr, but can't start tasks.")
                .small(),
        );
    }
}

/// The first sentence of a step's help, for menus.
fn short_help(step: &Step) -> &'static str {
    let help = step.help();
    help.split(". ").next().unwrap_or(help)
}

/// Hour and minute fields.
fn time_edit(ui: &mut Ui, id: impl AsIdSalt, time: &mut ClockTime) {
    ui.push_id(id, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let two_digits = |n: f64, _| format!("{n:02.0}");
        let mut hour = time.hour;
        let mut minute = time.minute;
        ui.add(
            DragValue::new(&mut hour)
                .range(0..=23)
                .custom_formatter(two_digits),
        );
        ui.label(":");
        ui.add(
            DragValue::new(&mut minute)
                .range(0..=59)
                .speed(0.5)
                .custom_formatter(two_digits),
        );
        *time = ClockTime::new(hour, minute);
    });
}

/// One toggle per weekday; without `allow_empty` the last day can't be turned off.
fn day_chips(ui: &mut Ui, days: &mut Vec<Day>, allow_empty: bool) {
    ui.spacing_mut().item_spacing.x = 3.0;
    for day in Day::ALL {
        let mut on = days.contains(&day);
        let last = on && days.len() == 1 && !allow_empty;
        if ui.selectable_label(on, day.short()).clicked() && !last {
            on = !on;
            days.retain(|d| *d != day);
            if on {
                days.push(day);
                days.sort();
            }
        }
    }
}

/// Comma-separated globs, kept as typed while being edited.
fn globs_edit(ui: &mut Ui, id: Id, globs: &mut Vec<String>) {
    let joined = globs.join(", ");
    let mut text = ui
        .data_mut(|data| data.get_temp::<String>(id))
        .unwrap_or_else(|| joined.clone());
    let response = ui.add(
        TextEdit::singleline(&mut text)
            .code_editor()
            .hint_text("linux*, nvidia*")
            .desired_width(220.0),
    );
    if response.changed() {
        let parsed: Vec<String> = text
            .split(',')
            .map(str::trim)
            .filter(|glob| !glob.is_empty())
            .map(str::to_owned)
            .collect();
        // An empty list would remove the condition mid-edit; ✕ does that instead.
        if !parsed.is_empty() {
            *globs = parsed;
        }
    }
    if response.has_focus() {
        ui.data_mut(|data| data.insert_temp(id, text));
    } else {
        ui.data_mut(|data| data.remove::<String>(id));
    }
    response
        .on_hover_text("Package names; * matches anything and ? one character. Case is ignored.");
}
