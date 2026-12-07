//! What the background service remembers between runs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{Outcome, Rule, Source, update_key};
use crate::Result;

/// How many past runs are kept.
pub(crate) const MAX_RUNS: usize = 60;

/// Memory of the background service, shared with the app through a JSON file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    /// Automations are paused from the tray.
    pub paused: bool,
    /// When updates were last checked in the background.
    pub last_check: Option<Timestamp>,
    /// Pending updates per source at the last check.
    pub pending: BTreeMap<String, usize>,
    /// Per-rule memory, by rule id.
    pub rules: BTreeMap<String, RuleState>,
    /// When each pending update was first noticed, by [`update_key`].
    pub first_seen: BTreeMap<String, Timestamp>,
    /// Recent runs, oldest first.
    pub runs: Vec<RunRecord>,
}

/// What one rule remembers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RuleState {
    /// When upgr first saw the rule; schedules don't fire for times before this.
    pub armed: Timestamp,
    /// When the rule last ran.
    #[serde(default)]
    pub last_run: Option<Timestamp>,
    /// Updates the rule has already reacted to, by source id.
    #[serde(default)]
    pub seen: BTreeMap<String, BTreeSet<String>>,
}

/// One past run of a rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RunRecord {
    /// When it started.
    pub at: Timestamp,
    pub rule: String,
    /// Rule title at the time.
    pub name: String,
    pub outcome: Outcome,
    /// One line about what it did.
    pub summary: String,
    /// One line per problem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// Full output of the commands it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<PathBuf>,
}

impl State {
    /// Reads the state at `path`; a missing or unreadable file starts afresh.
    pub(crate) fn load(path: &Path) -> Self {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                tracing::warn!("ignoring unreadable {}: {err}", path.display());
                Self::default()
            }),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(err) => {
                tracing::warn!("could not read {}: {err}", path.display());
                Self::default()
            }
        }
    }

    /// Writes the state to `path` atomically.
    pub(crate) fn save(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        crate::config::write_atomic(path, &bytes)
    }

    /// The memory of rule `id`, arming it at `now` on first sight.
    pub(crate) fn rule_mut(&mut self, id: &str, now: Timestamp) -> &mut RuleState {
        self.rules
            .entry(id.to_owned())
            .or_insert_with(|| RuleState {
                armed: now,
                last_run: None,
                seen: BTreeMap::new(),
            })
    }

    /// Arms new rules and forgets deleted ones.
    pub(crate) fn sync_rules(&mut self, rules: &[Rule], now: Timestamp) {
        self.rules
            .retain(|id, _| rules.iter().any(|rule| &rule.id == id));
        for rule in rules {
            self.rule_mut(&rule.id, now);
        }
    }

    /// Records the result of a check: pending counts and when each update was first seen.
    pub(crate) fn checked(&mut self, sources: &[Source], now: Timestamp) {
        self.last_check = Some(now);
        for source in sources {
            self.pending.insert(source.id.clone(), source.updates.len());
        }
        let checked: BTreeSet<&str> = sources.iter().map(|s| s.id.as_str()).collect();
        let current: BTreeSet<String> = sources
            .iter()
            .flat_map(|s| s.updates.iter().map(update_key))
            .collect();
        self.first_seen.retain(|key, _| {
            let manager = key.split('/').next().unwrap_or_default();
            !checked.contains(manager) || current.contains(key)
        });
        for key in current {
            self.first_seen.entry(key).or_insert(now);
        }
    }

    /// When `update` was first noticed.
    pub(crate) fn first_seen(&self, update: &crate::manager::Package) -> Option<Timestamp> {
        self.first_seen.get(&update_key(update)).copied()
    }

    /// Total pending updates at the last check.
    pub(crate) fn pending_total(&self) -> usize {
        self.pending.values().sum()
    }

    /// Adds a run, keeping the most recent few dozen; returns logs that are no longer referenced.
    pub(crate) fn record(&mut self, run: RunRecord) -> Vec<PathBuf> {
        self.runs.push(run);
        let excess = self.runs.len().saturating_sub(MAX_RUNS);
        self.runs
            .drain(..excess)
            .filter_map(|run| run.log)
            .collect()
    }
}

impl RuleState {
    /// Whether `source` has updates this rule has not reacted to.
    pub(crate) fn has_new(&self, source: &Source) -> bool {
        let seen = self.seen.get(&source.id);
        source
            .updates
            .iter()
            .any(|p| seen.is_none_or(|seen| !seen.contains(&update_key(p))))
    }

    /// Remembers the current updates of `source` as handled.
    pub(crate) fn mark_seen(&mut self, source: &Source) {
        self.seen.insert(
            source.id.clone(),
            source.updates.iter().map(update_key).collect(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::{Category, Package};

    fn source(updates: &[(&str, &str)]) -> Source {
        Source {
            id: "pacman".into(),
            name: "Pacman".into(),
            category: Category::System,
            root: true,
            updates: updates
                .iter()
                .map(|(name, version)| Package {
                    manager: "pacman".into(),
                    new_version: Some((*version).into()),
                    ..Package::named(*name)
                })
                .collect(),
        }
    }

    #[test]
    fn remembers_what_a_rule_has_seen() {
        let mut state = State::default();
        let now = Timestamp::UNIX_EPOCH;
        let rule = state.rule_mut("r", now);
        let first = source(&[("vim", "2")]);
        assert!(rule.has_new(&first));
        rule.mark_seen(&first);
        assert!(!rule.has_new(&first));
        assert!(rule.has_new(&source(&[("vim", "3")])));
        assert!(!rule.has_new(&source(&[])));
    }

    #[test]
    fn tracks_first_seen_and_forgets_installed_updates() {
        let mut state = State::default();
        let t0 = Timestamp::UNIX_EPOCH;
        let t1 = t0 + jiff::SignedDuration::from_hours(5);
        state.checked(&[source(&[("vim", "2"), ("git", "3")])], t0);
        state.checked(&[source(&[("vim", "2"), ("zsh", "1")])], t1);
        let vim = &source(&[("vim", "2")]).updates[0];
        let zsh = &source(&[("zsh", "1")]).updates[0];
        assert_eq!(state.first_seen(vim), Some(t0));
        assert_eq!(state.first_seen(zsh), Some(t1));
        assert_eq!(state.first_seen.len(), 2, "git was installed");
        assert_eq!(state.pending_total(), 2);
    }

    #[test]
    fn keeps_a_bounded_history_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let mut state = State::default();
        let mut dropped = Vec::new();
        for i in 0..MAX_RUNS + 2 {
            dropped.extend(state.record(RunRecord {
                at: Timestamp::UNIX_EPOCH,
                rule: format!("r{i}"),
                name: "R".into(),
                outcome: Outcome::Succeeded,
                summary: String::new(),
                problems: Vec::new(),
                log: Some(PathBuf::from(format!("{i}.log"))),
            }));
        }
        assert_eq!(state.runs.len(), MAX_RUNS);
        assert_eq!(dropped, [PathBuf::from("0.log"), PathBuf::from("1.log")]);
        state.sync_rules(&crate::automation::default_rules(), Timestamp::UNIX_EPOCH);
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), state);
        assert_eq!(
            State::load(&dir.path().join("missing.json")),
            State::default()
        );
    }
}
