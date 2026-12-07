//! Deciding whether and for which sources a rule runs.

use jiff::{Timestamp, ZonedDateTime};

use super::{ClockTime, Conditions, Day, Rule, Scope, Trigger};
use crate::manager::{Category, Manager, Package};

/// What a rule knows about one source when it is evaluated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub name: String,
    /// Family, for category scopes.
    pub category: Category,
    /// Whether upgrading it needs administrator rights.
    pub root: bool,
    /// Its pending updates, as last checked.
    pub updates: Vec<Package>,
}

impl Source {
    /// What a rule knows about `manager`, given its pending `updates`.
    pub fn new(manager: &dyn Manager, updates: Vec<Package>) -> Self {
        let meta = manager.meta();
        Self {
            id: meta.id.clone(),
            name: meta.name.clone(),
            category: meta.category,
            root: manager.upgrade_needs_root(),
            updates,
        }
    }
}

/// The world outside upgr that conditions look at.
#[derive(Debug, Clone)]
pub struct Env {
    /// The current local time.
    pub now: ZonedDateTime,
    /// Whether the computer runs on mains power.
    pub plugged_in: bool,
}

/// The sources rule `index` is about: its scope, where [`Scope::Others`] leaves
/// out every source covered by an earlier enabled rule with the same kind of trigger.
pub(crate) fn scope<'a>(rules: &[Rule], index: usize, sources: &'a [Source]) -> Vec<&'a Source> {
    let rule = &rules[index];
    let claimed = |source: &Source| {
        rules[..index].iter().any(|earlier| {
            earlier.enabled
                && earlier.same_family(rule)
                && earlier.scope != Scope::Others
                && earlier.scope.contains(source)
        })
    };
    sources
        .iter()
        .filter(|source| match &rule.scope {
            Scope::Others => !claimed(source),
            scope => scope.contains(source),
        })
        .collect()
}

impl Scope {
    /// Whether the scope names `source`; the catch-all names every source.
    fn contains(&self, source: &Source) -> bool {
        match self {
            Self::All | Self::Others => true,
            Self::Category(category) => source.category == *category,
            Self::Sources(ids) => ids.contains(&source.id),
        }
    }
}

impl Conditions {
    /// Checks that do not depend on a source: time, day and power.
    pub fn gate(&self, env: &Env) -> bool {
        if self.plugged_in && !env.plugged_in {
            return false;
        }
        if !self.days.is_empty() && !self.days.contains(&Day::from_weekday(env.now.weekday())) {
            return false;
        }
        if let Some([from, to]) = self.between {
            let time = env.now.time();
            let now = ClockTime::new(time.hour().cast_unsigned(), time.minute().cast_unsigned());
            let inside = if from <= to {
                from <= now && now < to
            } else {
                now >= from || now < to
            };
            if !inside {
                return false;
            }
        }
        true
    }

    /// Checks about one source and its updates.
    ///
    /// `first_seen` tells when an update was first noticed, for the waiting time.
    pub fn accepts(
        &self,
        source: &Source,
        env: &Env,
        first_seen: &dyn Fn(&Package) -> Option<Timestamp>,
    ) -> bool {
        if self.root.is_some_and(|root| root != source.root) {
            return false;
        }
        let updates = &source.updates;
        if self
            .min_updates
            .is_some_and(|min| updates.len() < min as usize)
        {
            return false;
        }
        let matches_any = |globs: &[String]| {
            updates
                .iter()
                .any(|p| globs.iter().any(|g| glob_match(g, &p.name)))
        };
        if !self.includes.is_empty() && !matches_any(&self.includes) {
            return false;
        }
        if !self.excludes.is_empty() && matches_any(&self.excludes) {
            return false;
        }
        if let Some(days) = self.waited_days {
            let oldest = updates.iter().filter_map(first_seen).min();
            let waited = oldest.map(|seen| env.now.timestamp().duration_since(seen));
            if waited.is_none_or(|waited| waited.as_hours() < i64::from(days) * 24) {
                return false;
            }
        }
        true
    }
}

impl Trigger {
    /// Whether a scheduled trigger should fire now.
    ///
    /// `last` is when the rule last ran and `armed` when upgr first saw it, so a
    /// new daily rule waits for its next time rather than firing for the past.
    /// A time missed while the computer was off is caught up once.
    pub fn is_due(&self, last: Option<Timestamp>, armed: Timestamp, now: &ZonedDateTime) -> bool {
        match self {
            Self::Interval { every } => {
                last.is_none_or(|last| now.timestamp().duration_since(last) >= every.duration())
            }
            Self::Daily { at, days } => previous_occurrence(*at, days, now)
                .is_some_and(|previous| previous > last.unwrap_or(armed).max(armed)),
            _ => false,
        }
    }

    /// When a scheduled trigger will fire next, if it is scheduled.
    pub fn next_run(
        &self,
        last: Option<Timestamp>,
        armed: Timestamp,
        now: &ZonedDateTime,
    ) -> Option<Timestamp> {
        if self.is_due(last, armed, now) {
            return Some(now.timestamp());
        }
        match self {
            Self::Interval { every } => {
                last.and_then(|last| last.checked_add(every.duration()).ok())
            }
            Self::Daily { at, days } => next_occurrence(*at, days, now),
            _ => None,
        }
    }
}

/// The occurrences of `at` on `days` (all when empty) from `from_day` days ago to `to_day` ahead.
fn occurrences(
    at: ClockTime,
    days: &[Day],
    now: &ZonedDateTime,
    range: std::ops::RangeInclusive<i64>,
) -> Vec<Timestamp> {
    let today = now.date();
    range
        .filter_map(|offset| {
            let date = today.checked_add(jiff::Span::new().days(offset)).ok()?;
            let day = Day::from_weekday(date.weekday());
            if !days.is_empty() && !days.contains(&day) {
                return None;
            }
            date.to_datetime(at.civil())
                .to_zoned_datetime(now.time_zone().clone())
                .ok()
                .map(|zoned| zoned.timestamp())
        })
        .collect()
}

fn previous_occurrence(at: ClockTime, days: &[Day], now: &ZonedDateTime) -> Option<Timestamp> {
    occurrences(at, days, now, -7..=0)
        .into_iter()
        .filter(|time| *time <= now.timestamp())
        .max()
}

fn next_occurrence(at: ClockTime, days: &[Day], now: &ZonedDateTime) -> Option<Timestamp> {
    occurrences(at, days, now, 0..=7)
        .into_iter()
        .find(|time| *time > now.timestamp())
}

/// Whether `name` matches `pattern`, where `*` is any run of characters and `?` one; case is ignored.
pub(super) fn glob_match(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.trim().to_lowercase().chars().collect();
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    p = star_p + 1;
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// Identifies one pending update across checks.
pub(crate) fn update_key(package: &Package) -> String {
    format!(
        "{}/{}/{}",
        package.manager,
        package.name,
        package.new_version.as_deref().unwrap_or("")
    )
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;

    use super::*;
    use crate::automation::{Action, Interval, default_rules};

    fn at(text: &str) -> ZonedDateTime {
        // 2026-12-07 is a Monday.
        jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M", text)
            .unwrap()
            .to_zoned_datetime(TimeZone::UTC)
            .unwrap()
    }

    fn env(text: &str) -> Env {
        Env {
            now: at(text),
            plugged_in: true,
        }
    }

    fn source(id: &str, category: Category, updates: &[&str]) -> Source {
        Source {
            id: id.into(),
            name: id.into(),
            category,
            root: id == "pacman",
            updates: updates
                .iter()
                .map(|name| Package {
                    manager: id.into(),
                    ..Package::named(*name)
                })
                .collect(),
        }
    }

    #[test]
    fn catch_all_skips_sources_claimed_above() {
        let sources = [
            source("pacman", Category::System, &["linux"]),
            source("flatpak", Category::Apps, &["org.App"]),
        ];
        let mut rules = default_rules();
        let ids = |list: Vec<&Source>| list.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        // The apps rule is disabled, so the catch-all covers everything.
        assert_eq!(ids(scope(&rules, 2, &sources)), ["pacman", "flatpak"]);
        rules[1].enabled = true;
        assert_eq!(ids(scope(&rules, 2, &sources)), ["pacman"]);
        assert_eq!(ids(scope(&rules, 1, &sources)), ["flatpak"]);
        // Rules about other triggers don't claim anything.
        assert_eq!(ids(scope(&rules, 0, &sources)), ["pacman", "flatpak"]);
    }

    #[test]
    fn gates_on_time_day_and_power() {
        let mut conditions = Conditions {
            between: Some([ClockTime::new(22, 0), ClockTime::new(6, 0)]),
            ..Conditions::default()
        };
        assert!(conditions.gate(&env("2026-12-07 23:30")));
        assert!(conditions.gate(&env("2026-12-07 05:59")));
        assert!(!conditions.gate(&env("2026-12-07 06:00")));
        assert!(!conditions.gate(&env("2026-12-07 12:00")));
        conditions.between = Some([ClockTime::new(9, 0), ClockTime::new(17, 0)]);
        assert!(conditions.gate(&env("2026-12-07 12:00")));
        assert!(!conditions.gate(&env("2026-12-07 08:00")));

        let weekend = Conditions {
            days: vec![Day::Sat, Day::Sun],
            ..Conditions::default()
        };
        assert!(!weekend.gate(&env("2026-12-07 12:00")));
        assert!(weekend.gate(&env("2026-12-12 12:00")));

        let power = Conditions {
            plugged_in: true,
            ..Conditions::default()
        };
        let mut unplugged = env("2026-12-07 12:00");
        unplugged.plugged_in = false;
        assert!(!power.gate(&unplugged));
        assert!(Conditions::default().gate(&unplugged));
    }

    #[test]
    fn accepts_by_updates_and_rights() {
        let env = env("2026-12-07 12:00");
        let never = |_: &Package| None;
        let pacman = source("pacman", Category::System, &["linux", "vim", "git"]);
        let flatpak = source("flatpak", Category::Apps, &["org.App"]);

        let careful = Conditions {
            excludes: vec!["linux*".into(), "nvidia*".into()],
            ..Conditions::default()
        };
        assert!(!careful.accepts(&pacman, &env, &never));
        assert!(careful.accepts(&flatpak, &env, &never));

        let kernel = Conditions {
            includes: vec!["LINUX".into()],
            ..Conditions::default()
        };
        assert!(kernel.accepts(&pacman, &env, &never));
        assert!(!kernel.accepts(&flatpak, &env, &never));

        let many = Conditions {
            min_updates: Some(3),
            ..Conditions::default()
        };
        assert!(many.accepts(&pacman, &env, &never));
        assert!(!many.accepts(&flatpak, &env, &never));

        let no_password = Conditions {
            root: Some(false),
            ..Conditions::default()
        };
        assert!(!no_password.accepts(&pacman, &env, &never));
        assert!(no_password.accepts(&flatpak, &env, &never));

        let patient = Conditions {
            waited_days: Some(7),
            ..Conditions::default()
        };
        assert!(!patient.accepts(&pacman, &env, &never));
        let eight_days_ago = env.now.timestamp() - jiff::SignedDuration::from_hours(8 * 24);
        let yesterday = env.now.timestamp() - jiff::SignedDuration::from_hours(24);
        assert!(
            patient.accepts(&pacman, &env, &|p| Some(if p.name == "vim" {
                eight_days_ago
            } else {
                yesterday
            }))
        );
        assert!(!patient.accepts(&pacman, &env, &|_| Some(yesterday)));
    }

    #[test]
    fn intervals_fire_after_their_period() {
        let trigger = Trigger::Interval {
            every: Interval::hours(6),
        };
        let now = at("2026-12-07 12:00");
        let armed = now.timestamp();
        assert!(trigger.is_due(None, armed, &now), "first run is immediate");
        let five_hours_ago = now.timestamp() - jiff::SignedDuration::from_hours(5);
        assert!(!trigger.is_due(Some(five_hours_ago), armed, &now));
        assert_eq!(
            trigger.next_run(Some(five_hours_ago), armed, &now),
            Some(now.timestamp() + jiff::SignedDuration::from_hours(1))
        );
        let seven_hours_ago = now.timestamp() - jiff::SignedDuration::from_hours(7);
        assert!(trigger.is_due(Some(seven_hours_ago), armed, &now));
    }

    #[test]
    fn daily_triggers_wait_for_their_time_and_catch_up_once() {
        let trigger = Trigger::Daily {
            at: ClockTime::new(3, 0),
            days: Vec::new(),
        };
        let noon = at("2026-12-07 12:00");
        assert!(
            !trigger.is_due(None, noon.timestamp(), &noon),
            "a new rule does not fire for this morning"
        );
        assert_eq!(
            trigger.next_run(None, noon.timestamp(), &noon),
            Some(at("2026-12-08 03:00").timestamp())
        );

        let armed = at("2026-12-01 10:00").timestamp();
        let ran = at("2026-12-05 03:00").timestamp();
        assert!(
            trigger.is_due(Some(ran), armed, &noon),
            "missed while off: catch up"
        );
        let ran_today = at("2026-12-07 03:01").timestamp();
        assert!(!trigger.is_due(Some(ran_today), armed, &noon));

        let sundays = Trigger::Daily {
            at: ClockTime::new(12, 0),
            days: vec![Day::Sun],
        };
        assert_eq!(
            sundays.next_run(Some(ran_today), armed, &noon),
            Some(at("2026-12-13 12:00").timestamp())
        );
        assert!(sundays.is_due(Some(armed), armed, &at("2026-12-06 12:00")));
        assert!(!Trigger::Startup.is_due(None, armed, &noon));
        assert!(
            default_rules()[0].then.contains(&Action::Check),
            "sanity check on defaults"
        );
    }

    #[test]
    fn globs() {
        assert!(glob_match("linux*", "linux-zen"));
        assert!(glob_match("*nvidia*", "lib32-nvidia-utils"));
        assert!(glob_match("vi?", "vim"));
        assert!(glob_match("*", ""));
        assert!(!glob_match("linux*", "util-linux"));
        assert!(!glob_match("vi?", "vi"));
        assert!(glob_match("a*b*c", "aXXbYYc"));
        assert!(!glob_match("a*b*c", "aXXbYY"));
    }
}
