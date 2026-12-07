//! Data the GUI keeps between frames.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::icons;
use super::jobs::Failure;
use crate::manager::{OpKind, Package};

/// The pages of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Overview,
    Updates,
    Discover,
    Installed,
    Activity,
    Automations,
    Settings,
}

impl View {
    pub(crate) const ALL: [Self; 7] = [
        Self::Overview,
        Self::Updates,
        Self::Discover,
        Self::Installed,
        Self::Activity,
        Self::Automations,
        Self::Settings,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Updates => "Updates",
            Self::Discover => "Discover",
            Self::Installed => "Installed",
            Self::Activity => "Activity",
            Self::Automations => "Automations",
            Self::Settings => "Settings",
        }
    }

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Self::Overview => icons::HOME,
            Self::Updates => icons::UPDATES,
            Self::Discover => icons::SEARCH,
            Self::Installed => icons::LIST,
            Self::Activity => icons::ACTIVITY,
            Self::Automations => icons::AUTOMATIONS,
            Self::Settings => icons::SETTINGS,
        }
    }

    pub(crate) fn subtitle(self) -> &'static str {
        match self {
            Self::Overview => "Everything installed on this computer, at a glance",
            Self::Updates => "Newer versions waiting to be installed",
            Self::Discover => "Find software across every source at once",
            Self::Installed => "Software installed by each source",
            Self::Activity => "Running and finished tasks, with their full output",
            Self::Automations => "Notifications, background checks and automatic updates",
            Self::Settings => "Everything here is saved to the config file",
        }
    }
}

/// The state of one query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Loadable {
    /// Running; the number identifies the request so stale answers can be dropped.
    Loading(u64),
    Ready(Vec<Package>),
    Failed(Failure),
}

/// Query results by kind and manager id.
#[derive(Debug, Default)]
pub(crate) struct Store {
    entries: HashMap<OpKind, HashMap<String, Loadable>>,
    /// Names of installed packages by manager id, to mark search results.
    installed: HashMap<String, HashSet<String>>,
}

impl Store {
    pub(crate) fn start(&mut self, kind: OpKind, id: &str, generation: u64) {
        self.entries
            .entry(kind)
            .or_default()
            .insert(id.to_owned(), Loadable::Loading(generation));
    }

    /// Records a result unless a newer request for the same query is already running.
    pub(crate) fn finish(
        &mut self,
        kind: OpKind,
        id: &str,
        generation: u64,
        result: Result<Vec<Package>, Failure>,
    ) {
        let Some(slot) = self.entries.get_mut(&kind).and_then(|map| map.get_mut(id)) else {
            return;
        };
        if *slot != Loadable::Loading(generation) {
            return;
        }
        if let (OpKind::Installed, Ok(list)) = (kind, &result) {
            let names = list.iter().map(|p| p.name.clone()).collect();
            self.installed.insert(id.to_owned(), names);
        }
        *slot = match result {
            Ok(list) => Loadable::Ready(list),
            Err(err) => Loadable::Failed(err),
        };
    }

    pub(crate) fn get(&self, kind: OpKind, id: &str) -> Option<&Loadable> {
        self.entries.get(&kind)?.get(id)
    }

    pub(crate) fn packages(&self, kind: OpKind, id: &str) -> &[Package] {
        match self.get(kind, id) {
            Some(Loadable::Ready(list)) => list,
            _ => &[],
        }
    }

    pub(crate) fn count(&self, kind: OpKind, id: &str) -> Option<usize> {
        match self.get(kind, id) {
            Some(Loadable::Ready(list)) => Some(list.len()),
            _ => None,
        }
    }

    pub(crate) fn is_loading(&self, kind: OpKind, id: &str) -> bool {
        matches!(self.get(kind, id), Some(Loadable::Loading(_)))
    }

    pub(crate) fn error(&self, kind: OpKind, id: &str) -> Option<&Failure> {
        match self.get(kind, id) {
            Some(Loadable::Failed(err)) => Some(err),
            _ => None,
        }
    }

    pub(crate) fn clear(&mut self, kind: OpKind) {
        self.entries.remove(&kind);
    }

    pub(crate) fn is_installed(&self, manager: &str, name: &str) -> bool {
        self.installed
            .get(manager)
            .is_some_and(|names| names.contains(name))
    }
}

/// A trial run of a custom source being edited.
pub(crate) struct Preview {
    pub(crate) generation: u64,
    /// `None` while the query runs.
    pub(crate) result: Option<Result<Vec<Package>, Failure>>,
}

/// A compact duration: `0.4s`, `12s`, `3m 05s`, `1h 02m`.
pub(crate) fn duration(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    match secs {
        0..10 => format!("{:.1}s", elapsed.as_secs_f32()),
        10..60 => format!("{secs}s"),
        60..3600 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs / 60 % 60),
    }
}

/// How long ago `instant` was, in words.
pub(crate) fn ago(instant: Instant) -> String {
    let elapsed = instant.elapsed().as_secs().cast_signed();
    crate::human::ago(jiff::SignedDuration::from_secs(elapsed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_stale_results() {
        let mut store = Store::default();
        store.start(OpKind::Search, "a", 1);
        store.start(OpKind::Search, "a", 2);
        store.finish(OpKind::Search, "a", 1, Ok(vec![Package::named("old")]));
        assert!(store.is_loading(OpKind::Search, "a"));
        store.finish(OpKind::Search, "a", 2, Ok(vec![Package::named("new")]));
        assert_eq!(store.packages(OpKind::Search, "a")[0].name, "new");
    }

    #[test]
    fn tracks_installed_names() {
        let mut store = Store::default();
        store.start(OpKind::Installed, "flatpak", 1);
        store.finish(
            OpKind::Installed,
            "flatpak",
            1,
            Ok(vec![Package::named("org.x.App")]),
        );
        assert!(store.is_installed("flatpak", "org.x.App"));
        assert!(!store.is_installed("snap", "org.x.App"));
        store.start(OpKind::Installed, "flatpak", 2);
        store.finish(OpKind::Installed, "flatpak", 2, Ok(Vec::new()));
        assert!(!store.is_installed("flatpak", "org.x.App"));
    }

    #[test]
    fn reports_errors_and_counts() {
        let mut store = Store::default();
        store.start(OpKind::Updates, "a", 1);
        assert_eq!(store.count(OpKind::Updates, "a"), None);
        let failure = Failure::new(&crate::Error::InvalidInput("boom".into()), &[]);
        store.finish(OpKind::Updates, "a", 1, Err(failure.clone()));
        assert_eq!(store.error(OpKind::Updates, "a"), Some(&failure));
        store.clear(OpKind::Updates);
        assert_eq!(store.get(OpKind::Updates, "a"), None);
    }

    #[test]
    fn formats_durations() {
        assert_eq!(duration(Duration::from_millis(420)), "0.4s");
        assert_eq!(duration(Duration::from_secs(34)), "34s");
        assert_eq!(duration(Duration::from_secs(185)), "3m 05s");
        assert_eq!(duration(Duration::from_mins(62)), "1h 02m");
        assert_eq!(ago(Instant::now()), "just now");
    }
}
