//! What a notification says, worked out from what a run knows.

use super::{Outcome, Rule, Source, TaskEvent};
use crate::human::join_and;
use crate::human::plural;
use crate::manager::OpKind;

/// Why a rule is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunContext {
    /// A check found updates; the run's sources carry them.
    Updates,
    /// A schedule came due.
    Schedule,
    /// upgr started in the background.
    Startup,
    /// Someone asked for it with "Run now".
    Manual,
    /// A task finished.
    Finished(TaskEvent),
}

/// How one source's part of a step went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StepResult {
    pub source: String,
    pub name: String,
    /// What the step did.
    pub kind: OpKind,
    pub outcome: Outcome,
    /// What went wrong, in plain language.
    pub problem: Option<String>,
}

/// Something a notification button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoteAction {
    /// Open the window on the updates page.
    ShowUpdates,
    /// Open the window on the automations page.
    ShowAutomations,
    /// Open the window on the activity page.
    ShowActivity,
    /// Open the window and ask to confirm upgrading these sources.
    Review(Vec<String>),
}

impl NoteAction {
    /// The button's text. macOS notifications get no buttons.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::ShowUpdates => "Show updates",
            Self::ShowAutomations => "Details",
            Self::ShowActivity => "Show",
            Self::Review(_) => "Update…",
        }
    }
}

/// A desktop notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Note {
    /// First line.
    pub title: String,
    /// Further lines.
    pub body: String,
    /// Shown more prominently, for problems.
    pub urgent: bool,
    /// What clicking the notification does.
    pub click: NoteAction,
    pub buttons: Vec<NoteAction>,
}

/// Describes what a run has done so far.
///
/// `sources` are the sources the run is about; after a check they carry what
/// was found. `steps` are results of tasks run earlier in the same rule.
pub(crate) fn note(
    rule: &Rule,
    context: &RunContext,
    sources: &[Source],
    checked: bool,
    steps: &[StepResult],
) -> Note {
    if !steps.is_empty() {
        return task_note(rule, steps);
    }
    match context {
        RunContext::Finished(event) => finished_note(event),
        RunContext::Updates => updates_note(sources),
        _ if checked => updates_note(sources),
        _ => Note {
            title: rule.title(),
            body: String::new(),
            urgent: false,
            click: NoteAction::ShowAutomations,
            buttons: Vec::new(),
        },
    }
}

fn updates_note(sources: &[Source]) -> Note {
    let with_updates: Vec<&Source> = sources.iter().filter(|s| !s.updates.is_empty()).collect();
    let total: usize = with_updates.iter().map(|s| s.updates.len()).sum();
    if total == 0 {
        return Note {
            title: "Everything is up to date".into(),
            body: String::new(),
            urgent: false,
            click: NoteAction::ShowUpdates,
            buttons: Vec::new(),
        };
    }
    let body = with_updates
        .iter()
        .map(|source| {
            let names: Vec<String> = source.updates.iter().map(|p| p.name.clone()).collect();
            let shown = if names.len() > 3 {
                format!("{} and {} more", names[..3].join(", "), names.len() - 3)
            } else {
                join_and(&names)
            };
            format!("{} ({}): {shown}", source.name, names.len())
        })
        .collect::<Vec<_>>()
        .join("\n");
    Note {
        title: format!("{} available", plural(total, "update")),
        body,
        urgent: false,
        click: NoteAction::ShowUpdates,
        buttons: vec![NoteAction::Review(
            with_updates.iter().map(|s| s.id.clone()).collect(),
        )],
    }
}

fn task_note(rule: &Rule, steps: &[StepResult]) -> Note {
    let problems: Vec<String> = steps
        .iter()
        .filter(|step| step.outcome != Outcome::Succeeded)
        .map(|step| match &step.problem {
            Some(problem) => format!("{}: {problem}", step.name),
            None => format!("{}: stopped", step.name),
        })
        .collect();
    if problems.is_empty() {
        let mut names: Vec<String> = Vec::new();
        for step in steps {
            if !names.contains(&step.name) {
                names.push(step.name.clone());
            }
        }
        let verb = match steps[0].kind {
            _ if steps.iter().any(|s| s.kind != steps[0].kind) => "Finished",
            OpKind::Upgrade => "Updated",
            OpKind::Refresh => "Refreshed",
            OpKind::Clean => "Cleaned up",
            _ => "Finished",
        };
        return Note {
            title: format!("{verb} {}", join_and(&names)),
            body: rule.title(),
            urgent: false,
            click: NoteAction::ShowAutomations,
            buttons: Vec::new(),
        };
    }
    let stopped = steps.iter().any(|s| s.outcome == Outcome::Stopped);
    Note {
        title: if stopped {
            format!("{} was stopped", rule.title())
        } else {
            format!("{} had problems", rule.title())
        },
        body: problems.join("\n"),
        urgent: !stopped,
        click: NoteAction::ShowAutomations,
        buttons: Vec::new(),
    }
}

fn finished_note(event: &TaskEvent) -> Note {
    let title = match event.outcome {
        Outcome::Succeeded => format!("{} finished", event.title),
        Outcome::Failed => format!("{} had problems", event.title),
        Outcome::Stopped => format!("{} was stopped", event.title),
    };
    Note {
        title,
        body: event.problems.join("\n"),
        urgent: event.outcome == Outcome::Failed,
        click: match event.by {
            super::Origin::Me => NoteAction::ShowActivity,
            _ => NoteAction::ShowAutomations,
        },
        buttons: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{Origin, default_rules};
    use crate::manager::{Category, Package};

    fn source(id: &str, names: &[&str]) -> Source {
        Source {
            id: id.into(),
            name: id.to_uppercase(),
            category: Category::System,
            root: false,
            updates: names.iter().map(|n| Package::named(*n)).collect(),
        }
    }

    #[test]
    fn summarises_updates_per_source() {
        let rule = &default_rules()[2];
        let sources = [
            source("a", &["one", "two", "three", "four", "five"]),
            source("b", &["six"]),
            source("c", &[]),
        ];
        let note = note(rule, &RunContext::Updates, &sources, false, &[]);
        assert_eq!(note.title, "6 updates available");
        assert_eq!(note.body, "A (5): one, two, three and 2 more\nB (1): six");
        assert_eq!(
            note.buttons,
            [NoteAction::Review(vec!["a".into(), "b".into()])]
        );
    }

    #[test]
    fn reports_tasks_from_the_same_run() {
        let rule = &default_rules()[1];
        let step = |source: &str, outcome, problem: Option<&str>| StepResult {
            source: source.into(),
            name: source.to_uppercase(),
            kind: OpKind::Upgrade,
            outcome,
            problem: problem.map(Into::into),
        };
        let ok = note(
            rule,
            &RunContext::Updates,
            &[],
            false,
            &[
                step("a", Outcome::Succeeded, None),
                step("b", Outcome::Succeeded, None),
            ],
        );
        assert_eq!(ok.title, "Updated A and B");
        assert!(!ok.urgent);
        let bad = note(
            rule,
            &RunContext::Updates,
            &[],
            false,
            &[
                step("a", Outcome::Succeeded, None),
                step("b", Outcome::Failed, Some("the database is locked")),
            ],
        );
        assert_eq!(bad.title, "Keep apps up to date had problems");
        assert_eq!(bad.body, "B: the database is locked");
        assert!(bad.urgent);
    }

    #[test]
    fn describes_finished_tasks() {
        let event = TaskEvent {
            title: "Update everything".into(),
            by: Origin::Me,
            outcome: Outcome::Failed,
            sources: vec!["a".into()],
            problems: vec!["AUR: a package could not be built".into()],
        };
        let note = note(
            &default_rules()[3],
            &RunContext::Finished(event),
            &[],
            false,
            &[],
        );
        assert_eq!(note.title, "Update everything had problems");
        assert_eq!(note.click, NoteAction::ShowActivity);
        let quiet = super::note(
            &default_rules()[0],
            &RunContext::Schedule,
            &[source("a", &[])],
            true,
            &[],
        );
        assert_eq!(quiet.title, "Everything is up to date");
    }
}
