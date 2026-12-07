//! Automations: rules that decide what upgr does on its own while it runs in the background.
//!
//! Every rule reads as a sentence made of four blocks:
//!
//! - **when** ([`Trigger`]): updates were found, a schedule came due, upgr
//!   started, or a task finished;
//! - **for** ([`Scope`]): which sources the rule is about, including
//!   [`Scope::Others`], a catch-all for sources no earlier rule covers;
//! - **if** ([`Conditions`]): optional checks that must all hold, such as
//!   "plugged in" or "updates include none of linux*";
//! - **then** ([`Action`]s): steps run in order, such as checking for updates,
//!   installing them or sending a notification.
//!
//! Notifications are only ever sent by rules, so the defaults in
//! [`default_rules`] are what decides when upgr speaks up.
//!
//! This module is pure: it describes and evaluates rules but never runs
//! anything. The background service in [`crate::service`] acts on it.

mod eval;
mod message;
mod state;
mod templates;
mod time;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub(crate) use eval::{Env, Source, scope, update_key};
pub(crate) use message::{Note, NoteAction, RunContext, StepResult, note};
pub(crate) use state::{RunRecord, State};
pub(crate) use templates::{are_default, default_rules, templates};
pub(crate) use time::{ClockTime, Day, Interval, TimeUnit};

use crate::human::join_and;
use crate::manager::Category;
use time::describe_days;

/// The shortest allowed interval between scheduled runs.
pub(crate) const MIN_INTERVAL_MINUTES: u32 = 5;

/// One automation: when something happens, for some sources, if conditions hold, do these steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Stable identifier, used to remember when the rule last ran.
    pub id: String,
    /// Shown in the interface and in notifications.
    #[serde(default)]
    pub name: String,
    /// Disabled rules are kept but never run.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// What starts the rule.
    pub when: Trigger,
    /// Which sources the rule is about.
    #[serde(rename = "for", default, skip_serializing_if = "Scope::is_all")]
    pub scope: Scope,
    /// Checks that must all hold.
    #[serde(rename = "if", default, skip_serializing_if = "Conditions::is_empty")]
    pub conditions: Conditions,
    /// Steps, run in order.
    pub then: Vec<Action>,
}

/// What starts a rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum Trigger {
    /// A background check found updates.
    Updates {
        /// Only react to updates this rule has not reacted to before.
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        only_new: bool,
    },
    /// Repeatedly, some time after the last run.
    Interval {
        /// Time between runs.
        every: Interval,
    },
    /// At a time of day, on some or all days of the week.
    Daily {
        /// Local time of day.
        at: ClockTime,
        /// Days to run on; empty means every day.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        days: Vec<Day>,
    },
    /// When upgr starts running in the background, usually at login.
    Startup,
    /// When a task (an upgrade, install, removal…) finishes.
    Finished {
        /// Outcomes to react to; empty means any.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        outcome: Vec<Outcome>,
        /// Whose tasks to react to.
        #[serde(default)]
        by: Origin,
    },
}

/// The kinds of [`Trigger`], for pickers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    Updates,
    Interval,
    Daily,
    Startup,
    Finished,
}

impl TriggerKind {
    pub const ALL: [Self; 5] = [
        Self::Updates,
        Self::Interval,
        Self::Daily,
        Self::Startup,
        Self::Finished,
    ];

    /// Short label for pickers.
    pub fn label(self) -> &'static str {
        match self {
            Self::Updates => "Updates are found",
            Self::Interval => "Every…",
            Self::Daily => "At a time of day",
            Self::Startup => "upgr starts",
            Self::Finished => "A task finishes",
        }
    }

    /// A sensible trigger of this kind.
    pub fn default_trigger(self) -> Trigger {
        match self {
            Self::Updates => Trigger::Updates { only_new: true },
            Self::Interval => Trigger::Interval {
                every: Interval::hours(6),
            },
            Self::Daily => Trigger::Daily {
                at: ClockTime::new(9, 0),
                days: Vec::new(),
            },
            Self::Startup => Trigger::Startup,
            Self::Finished => Trigger::Finished {
                outcome: vec![Outcome::Failed],
                by: Origin::Automation,
            },
        }
    }
}

impl Trigger {
    pub fn kind(&self) -> TriggerKind {
        match self {
            Self::Updates { .. } => TriggerKind::Updates,
            Self::Interval { .. } => TriggerKind::Interval,
            Self::Daily { .. } => TriggerKind::Daily,
            Self::Startup => TriggerKind::Startup,
            Self::Finished { .. } => TriggerKind::Finished,
        }
    }

    /// Whether the trigger fires on a clock rather than on an event.
    pub fn is_scheduled(&self) -> bool {
        matches!(self, Self::Interval { .. } | Self::Daily { .. })
    }

    /// Rules whose triggers share a family share the [`Scope::Others`] catch-all.
    fn family(&self) -> u8 {
        match self {
            Self::Updates { .. } => 0,
            Self::Interval { .. } | Self::Daily { .. } => 1,
            Self::Startup => 2,
            Self::Finished { .. } => 3,
        }
    }

    /// The trigger as the start of a sentence: "Every 6 hours".
    pub fn describe(&self) -> String {
        match self {
            Self::Updates { only_new: true } => "When new updates are found".into(),
            Self::Updates { only_new: false } => "Whenever a check finds updates".into(),
            Self::Interval { every } => format!("Every {}", every.describe()),
            Self::Daily { at, days } => format!("{} at {at}", describe_days(days)),
            Self::Startup => "When upgr starts in the background".into(),
            Self::Finished { outcome, by } => {
                let whose = match by {
                    Origin::Automation => "an automatic task",
                    Origin::Me => "a task you started",
                    Origin::Anyone => "any task",
                };
                let how = match outcome.as_slice() {
                    [] => "finishes".to_owned(),
                    [one] => one.verb().to_owned(),
                    many => many
                        .iter()
                        .map(|o| o.verb())
                        .collect::<Vec<_>>()
                        .join(" or "),
                };
                format!("When {whose} {how}")
            }
        }
    }
}

/// Which tasks a [`Trigger::Finished`] rule reacts to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Tasks started by automations.
    #[default]
    Automation,
    /// Tasks started by hand in the app.
    Me,
    /// Both.
    Anyone,
}

impl Origin {
    pub const ALL: [Self; 3] = [Self::Automation, Self::Me, Self::Anyone];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automation => "started by automations",
            Self::Me => "started by me",
            Self::Anyone => "started by anyone",
        }
    }

    /// Whether a task started by `by` matches this filter.
    pub fn matches(self, by: Self) -> bool {
        self == Self::Anyone || self == by
    }
}

/// How a task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Every step worked.
    Succeeded,
    /// At least one step failed.
    Failed,
    /// Someone stopped it.
    Stopped,
}

impl Outcome {
    pub const ALL: [Self; 3] = [Self::Succeeded, Self::Failed, Self::Stopped];

    pub fn label(self) -> &'static str {
        match self {
            Self::Succeeded => "Succeeded",
            Self::Failed => "Had problems",
            Self::Stopped => "Was stopped",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeds",
            Self::Failed => "has problems",
            Self::Stopped => "is stopped",
        }
    }
}

/// Which sources a rule is about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Scope {
    /// Every active source.
    #[default]
    All,
    /// Catch-all: every source that no earlier rule with the same kind of trigger covers.
    Others,
    /// Sources of one family, such as apps.
    Category(Category),
    /// Sources picked by id.
    Sources(Vec<String>),
}

impl Scope {
    fn is_all(&self) -> bool {
        *self == Self::All
    }

    /// The scope as a phrase: "all sources", "Flatpak and Snap".
    pub fn describe(&self, name: &dyn Fn(&str) -> String) -> String {
        match self {
            Self::All => "all sources".into(),
            Self::Others => "every other source".into(),
            Self::Category(category) => format!("{} sources", category.label()),
            Self::Sources(ids) => join_and(&ids.iter().map(|id| name(id)).collect::<Vec<_>>()),
        }
    }
}

impl Serialize for Scope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::All => serializer.serialize_str("all"),
            Self::Others => serializer.serialize_str("others"),
            Self::Category(category) => category.serialize(serializer),
            Self::Sources(ids) => ids.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Word(String),
            List(Vec<String>),
        }
        match Repr::deserialize(deserializer)? {
            Repr::List(ids) => Ok(Self::Sources(ids)),
            Repr::Word(word) => match word.as_str() {
                "all" => Ok(Self::All),
                "others" => Ok(Self::Others),
                _ => Category::deserialize(serde::de::value::StrDeserializer::<D::Error>::new(
                    &word,
                ))
                .map(Self::Category)
                .map_err(|_| {
                    serde::de::Error::custom(format!(
                        "unknown scope `{word}`: use all, others, system, apps, containers, dev, \
                         custom or a list of source ids"
                    ))
                }),
            },
        }
    }
}

/// Checks that must all hold for a rule to run. Unset checks always pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Conditions {
    /// Local time window; it may wrap past midnight.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub between: Option<[ClockTime; 2]>,
    /// Days of the week.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub days: Vec<Day>,
    /// The computer is not running on battery.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub plugged_in: bool,
    /// Whether the source needs administrator rights (a password) to upgrade.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<bool>,
    /// The source has at least this many updates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_updates: Option<u32>,
    /// At least one update's name matches one of these globs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub includes: Vec<String>,
    /// No update's name matches any of these globs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excludes: Vec<String>,
    /// The oldest update has been waiting at least this many days.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waited_days: Option<u32>,
}

/// The kinds of condition, for pickers and blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionKind {
    Between,
    Days,
    PluggedIn,
    Root,
    MinUpdates,
    Includes,
    Excludes,
    Waited,
}

impl ConditionKind {
    pub const ALL: [Self; 8] = [
        Self::Between,
        Self::Days,
        Self::PluggedIn,
        Self::Root,
        Self::MinUpdates,
        Self::Includes,
        Self::Excludes,
        Self::Waited,
    ];

    /// Label for the "add condition" menu.
    pub fn label(self) -> &'static str {
        match self {
            Self::Between => "Time of day",
            Self::Days => "Day of the week",
            Self::PluggedIn => "Plugged in",
            Self::Root => "Needs a password",
            Self::MinUpdates => "Number of updates",
            Self::Includes => "Updates include…",
            Self::Excludes => "Updates don't include…",
            Self::Waited => "Updates have waited…",
        }
    }

    /// One line explaining the condition.
    pub fn help(self) -> &'static str {
        match self {
            Self::Between => "Only run inside a time window, which may cross midnight",
            Self::Days => "Only run on some days of the week",
            Self::PluggedIn => "Skip while the computer runs on battery",
            Self::Root => "Only sources that do (or don't) need administrator rights to update",
            Self::MinUpdates => "Wait until a source has piled up some updates",
            Self::Includes => "Only when an update's name matches a pattern, like linux*",
            Self::Excludes => "Hold back a source while an update's name matches a pattern",
            Self::Waited => "Only once updates have been waiting a while",
        }
    }

    /// Whether the condition needs to know about pending updates.
    pub fn needs_updates(self) -> bool {
        matches!(
            self,
            Self::MinUpdates | Self::Includes | Self::Excludes | Self::Waited
        )
    }

    /// Whether the condition can be used with `trigger`.
    pub fn allowed(self, trigger: &Trigger) -> bool {
        !self.needs_updates() || trigger.kind() == TriggerKind::Updates
    }

    /// Whether `conditions` uses this kind.
    pub fn is_set(self, conditions: &Conditions) -> bool {
        match self {
            Self::Between => conditions.between.is_some(),
            Self::Days => !conditions.days.is_empty(),
            Self::PluggedIn => conditions.plugged_in,
            Self::Root => conditions.root.is_some(),
            Self::MinUpdates => conditions.min_updates.is_some(),
            Self::Includes => !conditions.includes.is_empty(),
            Self::Excludes => !conditions.excludes.is_empty(),
            Self::Waited => conditions.waited_days.is_some(),
        }
    }

    /// Adds this kind to `conditions` with a sensible starting value.
    pub fn add(self, conditions: &mut Conditions) {
        match self {
            Self::Between => {
                conditions.between = Some([ClockTime::new(22, 0), ClockTime::new(6, 0)]);
            }
            Self::Days => conditions.days = vec![Day::Sat, Day::Sun],
            Self::PluggedIn => conditions.plugged_in = true,
            Self::Root => conditions.root = Some(false),
            Self::MinUpdates => conditions.min_updates = Some(10),
            Self::Includes => conditions.includes = vec!["linux*".into()],
            Self::Excludes => conditions.excludes = vec!["linux*".into(), "nvidia*".into()],
            Self::Waited => conditions.waited_days = Some(7),
        }
    }

    /// Removes this kind from `conditions`.
    pub fn clear(self, conditions: &mut Conditions) {
        match self {
            Self::Between => conditions.between = None,
            Self::Days => conditions.days.clear(),
            Self::PluggedIn => conditions.plugged_in = false,
            Self::Root => conditions.root = None,
            Self::MinUpdates => conditions.min_updates = None,
            Self::Includes => conditions.includes.clear(),
            Self::Excludes => conditions.excludes.clear(),
            Self::Waited => conditions.waited_days = None,
        }
    }
}

impl Conditions {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The kinds that are set, in display order.
    pub fn kinds(&self) -> Vec<ConditionKind> {
        ConditionKind::ALL
            .into_iter()
            .filter(|kind| kind.is_set(self))
            .collect()
    }

    /// Each set condition as a short phrase: "plugged in", "between 22:00 and 06:00".
    pub fn describe(&self) -> Vec<String> {
        let mut parts = Vec::new();
        if let Some([from, to]) = self.between {
            parts.push(format!("between {from} and {to}"));
        }
        if !self.days.is_empty() {
            parts.push(format!("on {}", describe_days(&self.days).to_lowercase()));
        }
        if self.plugged_in {
            parts.push("plugged in".into());
        }
        match self.root {
            Some(true) => parts.push("needs a password".into()),
            Some(false) => parts.push("no password needed".into()),
            None => {}
        }
        if let Some(min) = self.min_updates {
            parts.push(format!("at least {min} updates"));
        }
        if !self.includes.is_empty() {
            parts.push(format!("updates include {}", self.includes.join(", ")));
        }
        if !self.excludes.is_empty() {
            parts.push(format!("no updates to {}", self.excludes.join(", ")));
        }
        if let Some(days) = self.waited_days {
            parts.push(format!("waiting {days}+ days"));
        }
        parts
    }
}

/// One step of a rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Look for updates; rules triggered by updates react to what is found.
    Check,
    /// Show a desktop notification describing what happened.
    Notify,
    /// Install every pending update of the sources.
    Upgrade,
    Refresh,
    /// Clear caches and unused dependencies.
    Clean,
    Run(String),
    /// Open the upgr window.
    Open,
}

impl Action {
    /// One of each action, in menu order.
    pub fn palette() -> [Self; 7] {
        [
            Self::Check,
            Self::Notify,
            Self::Upgrade,
            Self::Refresh,
            Self::Clean,
            Self::Run(String::new()),
            Self::Open,
        ]
    }

    /// Label for blocks and menus.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Check => "Check for updates",
            Self::Notify => "Send a notification",
            Self::Upgrade => "Install updates",
            Self::Refresh => "Refresh package lists",
            Self::Clean => "Clean up caches",
            Self::Run(_) => "Run a command",
            Self::Open => "Open upgr",
        }
    }

    /// One line explaining the step.
    pub fn help(&self) -> &'static str {
        match self {
            Self::Check => "Ask each source for updates; “Updates are found” rules react to them",
            Self::Notify => "Describe what happened in a desktop notification",
            Self::Upgrade => {
                "Upgrade each source that has updates. Sources that need a password ask for it"
            }
            Self::Refresh => "Synchronise package databases",
            Self::Clean => "Remove caches and packages nothing needs any more",
            Self::Run(_) => {
                "Runs with sh -c. UPGR_SOURCES and UPGR_UPDATES describe what the rule is about. \
                 If it fails, later steps that change things are skipped"
            }
            Self::Open => "Bring up the upgr window",
        }
    }

    /// Whether the step can be used with `trigger`.
    ///
    /// Rules reacting to finished tasks may not start tasks, so they cannot loop,
    /// and rules reacting to updates may not check for them again.
    pub fn allowed(&self, trigger: &Trigger) -> bool {
        match trigger.kind() {
            TriggerKind::Finished => matches!(self, Self::Notify | Self::Run(_) | Self::Open),
            TriggerKind::Updates => *self != Self::Check,
            _ => true,
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Run(command) => format!("run `{command}`"),
            other => {
                let label = other.label();
                let mut chars = label.chars();
                chars.next().map_or_else(String::new, |first| {
                    first.to_lowercase().chain(chars).collect()
                })
            }
        }
    }
}

impl Rule {
    /// The rule as one sentence, for collapsed cards and the command line.
    pub fn describe(&self, name: &dyn Fn(&str) -> String) -> String {
        let mut text = format!(
            "{}, for {}",
            self.when.describe(),
            self.scope.describe(name)
        );
        let conditions = self.conditions.describe();
        if !conditions.is_empty() {
            text.push_str(", if ");
            text.push_str(&join_and(&conditions));
        }
        let steps: Vec<String> = self.then.iter().map(Action::describe).collect();
        text.push_str(": ");
        text.push_str(if steps.is_empty() {
            "nothing"
        } else {
            &steps[0]
        });
        for step in steps.iter().skip(1) {
            text.push_str(", then ");
            text.push_str(step);
        }
        text
    }

    /// The name, or the description when the name is empty.
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() {
            self.describe(&|id| id.to_owned())
        } else {
            self.name.clone()
        }
    }

    /// Checks what serde cannot.
    pub fn validate(&self) -> Result<(), String> {
        if !crate::config::is_valid_id(&self.id) {
            return Err(format!(
                "automation id `{}` must use only a-z, 0-9, - and _",
                self.id
            ));
        }
        let fail = |message: String| Err(format!("automation `{}`: {message}", self.id));
        if self.then.is_empty() {
            return fail("add at least one step".into());
        }
        match &self.when {
            Trigger::Interval { every } if every.0 < MIN_INTERVAL_MINUTES => {
                return fail(format!("run at most every {MIN_INTERVAL_MINUTES} minutes"));
            }
            _ => {}
        }
        if let Scope::Sources(ids) = &self.scope
            && ids.is_empty()
        {
            return fail("pick at least one source".into());
        }
        for kind in self.conditions.kinds() {
            if !kind.allowed(&self.when) {
                return fail(format!(
                    "\"{}\" only works with \"{}\"",
                    kind.label(),
                    TriggerKind::Updates.label()
                ));
            }
        }
        if let Some([from, to]) = self.conditions.between
            && from == to
        {
            return fail("the time window starts and ends at the same time".into());
        }
        let globs = self
            .conditions
            .includes
            .iter()
            .chain(&self.conditions.excludes);
        if globs.clone().any(|glob| glob.trim().is_empty()) {
            return fail("package patterns cannot be empty".into());
        }
        for action in &self.then {
            if !action.allowed(&self.when) {
                return fail(format!(
                    "\"{}\" can't be used with \"{}\"",
                    action.label(),
                    self.when.kind().label()
                ));
            }
            if let Action::Run(command) = action
                && command.trim().is_empty()
            {
                return fail("the command to run is empty".into());
            }
        }
        Ok(())
    }

    /// Whether `self` and `other` compete for [`Scope::Others`].
    pub fn same_family(&self, other: &Self) -> bool {
        self.when.family() == other.when.family()
    }
}

/// A task that finished, as reported to [`Trigger::Finished`] rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TaskEvent {
    /// The task's title, such as "Update everything".
    pub title: String,
    /// Who started it: [`Origin::Automation`] or [`Origin::Me`].
    pub by: Origin,
    pub outcome: Outcome,
    /// Ids of the sources it involved.
    pub sources: Vec<String>,
    /// One line per problem, such as "Pacman: the database is locked".
    #[serde(default)]
    pub problems: Vec<String>,
}

/// Checks a list of rules: each must be valid and ids must be unique.
pub(crate) fn validate(rules: &[Rule]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for rule in rules {
        rule.validate()?;
        if !seen.insert(rule.id.as_str()) {
            return Err(format!("automation `{}` is defined twice", rule.id));
        }
    }
    Ok(())
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_true(value: &bool) -> bool {
    *value
}

fn yes() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Wrap {
        automation: Vec<Rule>,
    }

    #[test]
    fn defaults_and_templates_are_valid() {
        validate(&default_rules()).unwrap();
        for template in templates() {
            template.rule.validate().expect(template.label);
        }
    }

    #[test]
    fn rules_round_trip_through_toml() {
        let mut rules = default_rules();
        rules.extend(templates().into_iter().map(|t| t.rule));
        rules.push(Rule {
            id: "snap".into(),
            name: "Snapshot first".into(),
            enabled: true,
            when: Trigger::Updates { only_new: false },
            scope: Scope::Sources(vec!["pacman".into(), "aur".into()]),
            conditions: Conditions {
                between: Some([ClockTime::new(22, 0), ClockTime::new(6, 30)]),
                ..Conditions::default()
            },
            then: vec![Action::Run("snapper create".into()), Action::Upgrade],
        });
        let wrap = Wrap { automation: rules };
        let text = toml::to_string_pretty(&wrap).unwrap();
        let back: Wrap = toml::from_str(&text).unwrap();
        assert_eq!(back, wrap, "{text}");
    }

    #[test]
    fn parses_hand_written_rules() {
        let wrap: Wrap = toml::from_str(
            r#"
            [[automation]]
            id = "apps"
            name = "Apps"
            when = { on = "updates" }
            for = "apps"
            if = { plugged_in = true, excludes = ["linux*"] }
            then = ["upgrade", { run = "echo done" }, "notify"]

            [[automation]]
            id = "nightly"
            when = { on = "daily", at = "03:00", days = ["sat", "sun"] }
            for = ["flatpak"]
            then = ["check"]
            "#,
        )
        .unwrap();
        let [apps, nightly] = wrap.automation.as_slice() else {
            panic!("two rules");
        };
        assert_eq!(apps.scope, Scope::Category(Category::Apps));
        assert!(apps.conditions.plugged_in);
        assert_eq!(apps.then[1], Action::Run("echo done".into()));
        assert_eq!(
            nightly.when,
            Trigger::Daily {
                at: ClockTime::new(3, 0),
                days: vec![Day::Sat, Day::Sun]
            }
        );
        assert_eq!(nightly.scope, Scope::Sources(vec!["flatpak".into()]));
        validate(&wrap.automation).unwrap();
    }

    #[test]
    fn rejects_mistakes() {
        let bad = |text: &str| toml::from_str::<Wrap>(text).expect_err(text).to_string();
        assert!(bad("[[automation]]\nid='a'\nwhen={on='weekly'}\nthen=[]").contains("weekly"));
        assert!(
            bad("[[automation]]\nid='a'\nwhen={on='updates'}\nfor='everything'\nthen=[]")
                .contains("everything")
        );
        assert!(
            bad("[[automation]]\nid='a'\nwhen={on='interval', every='6x'}\nthen=[]").contains("6x")
        );
        assert!(
            bad("[[automation]]\nid='a'\nwhen={on='daily', at='25:00'}\nthen=[]").contains("25:00")
        );
        assert!(
            bad("[[automation]]\nid='a'\nwhen={on='updates'}\nif={sunny=true}\nthen=[]")
                .contains("sunny")
        );

        let mut rule = default_rules().remove(3);
        rule.then.push(Action::Upgrade);
        assert!(
            rule.validate().is_err(),
            "finished rules cannot start tasks"
        );
        let mut rule = default_rules().remove(0);
        rule.conditions.min_updates = Some(3);
        assert!(rule.validate().is_err(), "update conditions need updates");
        rule.conditions.min_updates = None;
        rule.when = Trigger::Interval { every: Interval(1) };
        assert!(rule.validate().is_err(), "too frequent");
        rule.id = "Bad Id".into();
        assert!(rule.validate().is_err());
        let twice = vec![default_rules().remove(0), default_rules().remove(0)];
        assert!(validate(&twice).is_err());
    }

    #[test]
    fn intervals_parse_and_print() {
        for (text, minutes, shown) in [
            ("30m", 30, "30m"),
            ("6h", 360, "6h"),
            ("1d", 1440, "1d"),
            ("1h30m", 90, "1h30m"),
            ("36h", 2160, "1d12h"),
        ] {
            let interval: Interval = text.parse().expect(text);
            assert_eq!(interval.0, minutes);
            assert_eq!(interval.to_string(), shown);
        }
        for bad in ["", "6", "h", "0h", "6 h", "-1h"] {
            assert!(bad.parse::<Interval>().is_err(), "{bad:?}");
        }
        assert_eq!(Interval(90).split(), (90, TimeUnit::Minutes));
        assert_eq!(Interval(2880).split(), (2, TimeUnit::Days));
        assert_eq!(Interval::hours(1).describe(), "hour");
        assert_eq!(Interval::hours(6).describe(), "6 hours");
    }

    #[test]
    fn describes_rules_as_sentences() {
        let name = |id: &str| id.to_uppercase();
        let rules = default_rules();
        assert_eq!(
            rules[0].describe(&name),
            "Every 6 hours, for all sources: check for updates"
        );
        assert_eq!(
            rules[1].describe(&name),
            "When new updates are found, for Apps sources, if plugged in: install updates"
        );
        assert_eq!(
            rules[3].describe(&name),
            "When an automatic task has problems, for all sources: send a notification"
        );
        let mut custom = rules[0].clone();
        custom.when = Trigger::Daily {
            at: ClockTime::new(3, 0),
            days: vec![Day::Sun, Day::Sat],
        };
        custom.scope = Scope::Sources(vec!["a".into(), "b".into(), "c".into()]);
        custom.then.push(Action::Upgrade);
        assert_eq!(
            custom.describe(&name),
            "Weekends at 03:00, for A, B and C: check for updates, then install updates"
        );
    }
}
