//! The rules a new config starts with, and starting points for new ones.

use std::sync::LazyLock;

use super::{Action, ClockTime, Conditions, Day, Interval, Origin, Outcome, Rule, Scope, Trigger};
use crate::manager::Category;

/// A rule from a template, ready to be edited.
#[derive(Debug, Clone)]
pub(crate) struct Template {
    pub label: &'static str,
    pub help: &'static str,
    /// The rule; its id is a base to make unique.
    pub rule: Rule,
}

fn rule(id: &str, name: &str, when: Trigger, scope: Scope, then: Vec<Action>) -> Rule {
    Rule {
        id: id.into(),
        name: name.into(),
        enabled: true,
        when,
        scope,
        conditions: Conditions::default(),
        then,
    }
}

/// The rules a new config starts with.
///
/// Updates are checked every few hours. Apps can be kept up to date on their own,
/// which is off until enabled. Every other source raises a notification, and so
/// does any automatic task that has problems.
pub(crate) fn default_rules() -> Vec<Rule> {
    DEFAULTS.clone()
}

/// Whether `rules` are exactly the defaults, compared without building them again.
pub(crate) fn are_default(rules: &[Rule]) -> bool {
    rules == DEFAULTS.as_slice()
}

static DEFAULTS: LazyLock<Vec<Rule>> = LazyLock::new(build_defaults);

fn build_defaults() -> Vec<Rule> {
    let mut apps = rule(
        "apps",
        "Keep apps up to date",
        Trigger::Updates { only_new: true },
        Scope::Category(Category::Apps),
        vec![Action::Upgrade],
    );
    apps.enabled = false;
    apps.conditions.plugged_in = true;
    vec![
        rule(
            "check",
            "Check for updates",
            Trigger::Interval {
                every: Interval::hours(6),
            },
            Scope::All,
            vec![Action::Check],
        ),
        apps,
        rule(
            "notify-updates",
            "Tell me about new updates",
            Trigger::Updates { only_new: true },
            Scope::Others,
            vec![Action::Notify],
        ),
        rule(
            "notify-problems",
            "Tell me when something goes wrong",
            Trigger::Finished {
                outcome: vec![Outcome::Failed],
                by: Origin::Automation,
            },
            Scope::All,
            vec![Action::Notify],
        ),
    ]
}

/// Starting points offered when adding an automation.
#[allow(clippy::too_many_lines)]
pub(crate) fn templates() -> Vec<Template> {
    let mut nightly = rule(
        "nightly",
        "Update overnight",
        Trigger::Daily {
            at: ClockTime::new(3, 0),
            days: Vec::new(),
        },
        Scope::All,
        vec![Action::Check, Action::Upgrade],
    );
    nightly.conditions.root = Some(false);
    nightly.conditions.plugged_in = true;
    let mut careful = rule(
        "system",
        "Update the system, but not the kernel or drivers",
        Trigger::Updates { only_new: true },
        Scope::Category(Category::System),
        vec![Action::Upgrade, Action::Notify],
    );
    careful.conditions.excludes = vec!["linux*".into(), "nvidia*".into(), "mesa*".into()];
    let mut nag = rule(
        "remind",
        "Remind me about old updates",
        Trigger::Updates { only_new: false },
        Scope::All,
        vec![Action::Notify],
    );
    nag.conditions.waited_days = Some(7);
    let mut pile = rule(
        "batch",
        "Only tell me once updates pile up",
        Trigger::Updates { only_new: true },
        Scope::Others,
        vec![Action::Notify],
    );
    pile.conditions.min_updates = Some(10);
    vec![
        Template {
            label: "Blank",
            help: "Start from scratch",
            rule: rule(
                "automation",
                "",
                Trigger::Updates { only_new: true },
                Scope::All,
                vec![Action::Notify],
            ),
        },
        Template {
            label: "Check for updates regularly",
            help: "Look for updates every few hours",
            rule: default_rules().remove(0),
        },
        Template {
            label: "Notify me about new updates",
            help: "A notification when sources have something new",
            rule: default_rules().remove(2),
        },
        Template {
            label: "Keep apps up to date",
            help: "Install app updates as soon as they're found",
            rule: {
                let mut apps = default_rules().remove(1);
                apps.enabled = true;
                apps
            },
        },
        Template {
            label: "Update overnight",
            help: "Install everything that needs no password at 03:00",
            rule: nightly,
        },
        Template {
            label: "Update carefully",
            help: "Hold back system updates that touch the kernel or drivers",
            rule: careful,
        },
        Template {
            label: "Only when updates pile up",
            help: "Stay quiet until there are at least 10 updates",
            rule: pile,
        },
        Template {
            label: "Remind me about old updates",
            help: "Keep nudging once updates have waited a week",
            rule: nag,
        },
        Template {
            label: "Weekly clean-up",
            help: "Clear caches every Sunday at noon",
            rule: rule(
                "clean",
                "Clean up every week",
                Trigger::Daily {
                    at: ClockTime::new(12, 0),
                    days: vec![Day::Sun],
                },
                Scope::All,
                vec![Action::Clean],
            ),
        },
        Template {
            label: "When my own updates finish",
            help: "A notification when a task you started is done",
            rule: rule(
                "my-tasks",
                "Tell me when my tasks finish",
                Trigger::Finished {
                    outcome: Vec::new(),
                    by: Origin::Me,
                },
                Scope::All,
                vec![Action::Notify],
            ),
        },
        Template {
            label: "Tell me when something goes wrong",
            help: "A notification when an automatic task has problems",
            rule: default_rules().remove(3),
        },
    ]
}
