//! `upgr install` and `upgr remove`: finding the source for each name, then running.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::bail;

use super::output::{self, BOLD, DIM, GOOD, Spinner};
use super::prompt::{self, Pick};
use crate::engine::{Engine, QueryResult};
use crate::human::plural;
use crate::manager::{Manager, OpKind, Operation, Package};
use crate::resolve::{self, Candidate, Decision, Match};

/// Whether we're installing or removing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    Install,
    Remove,
}

impl Change {
    fn kind(self) -> OpKind {
        match self {
            Self::Install => OpKind::Install,
            Self::Remove => OpKind::Remove,
        }
    }

    /// What is asked of each source to find candidates.
    fn lookup(self) -> OpKind {
        match self {
            Self::Install => OpKind::Search,
            Self::Remove => OpKind::Installed,
        }
    }

    fn operation(self, packages: Vec<String>) -> Operation {
        match self {
            Self::Install => Operation::Install(packages),
            Self::Remove => Operation::Remove(packages),
        }
    }
}

/// Some sources, in order.
type Sources = Vec<Arc<dyn Manager>>;

/// One name from the command line and where it may come from.
struct Target {
    query: String,
    /// Sources allowed for it, all supporting the change.
    sources: Vec<Arc<dyn Manager>>,
    /// Whether the user named the sources, rather than leaving it to upgr.
    named: bool,
}

/// A package to change with one source, and why that source.
struct Choice {
    manager: Arc<dyn Manager>,
    package: Package,
    query: String,
    why: String,
}

/// What became of one target.
enum Resolved {
    Use(Vec<Choice>),
    Skip,
    Quit,
    Done(String),
    Missing(String),
}

/// Settings that shape how targets are resolved.
pub(super) struct Mode {
    pub(super) change: Change,
    pub(super) ask: bool,
    pub(super) dry_run: bool,
}

/// Resolves every argument to a source, then installs or removes them.
pub(super) fn run(
    engine: &Engine,
    args: &[String],
    from: &[String],
    mode: &Mode,
) -> anyhow::Result<bool> {
    let targets = args
        .iter()
        .map(|arg| target(engine, arg, from, mode.change))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let results = look_up(engine, &targets, mode.change);

    let mut choices = Vec::new();
    let mut missing = Vec::new();
    for (target, results) in targets.iter().zip(&results) {
        match resolve(engine, target, results, mode) {
            Resolved::Use(picked) => choices.extend(picked),
            Resolved::Skip => {}
            Resolved::Done(message) => println_done(&message),
            Resolved::Missing(message) => missing.push(message),
            Resolved::Quit => {
                output::hint("Cancelled; nothing was changed.");
                return Ok(false);
            }
        }
    }
    if !missing.is_empty() {
        for message in &missing {
            output::error(message);
        }
        let verb = match mode.change {
            Change::Install => "installed",
            Change::Remove => "removed",
        };
        output::hint(&format!("Nothing was {verb}."));
        return Ok(false);
    }
    if choices.is_empty() {
        return Ok(true);
    }
    for choice in &choices {
        announce(choice, mode.change);
    }
    let plans = group(choices)
        .into_iter()
        .map(|(manager, names)| (manager, mode.change.operation(names)))
        .collect();
    Ok(super::run_each(engine, plans, mode.dry_run))
}

/// Parses `source:name`, or applies `--from`, or allows every active source.
fn target(engine: &Engine, arg: &str, from: &[String], change: Change) -> anyhow::Result<Target> {
    let (named, query) = match arg.split_once(':') {
        Some((source, name)) if engine.manager(source).is_ok() => (vec![source.to_owned()], name),
        _ => (from.to_vec(), arg),
    };
    change.operation(vec![query.to_owned()]).validate()?;
    let sources = engine.select(&named, change.kind())?;
    if sources.is_empty() {
        bail!(
            "no enabled source can {}; see `upgr sources`",
            change.kind()
        );
    }
    Ok(Target {
        query: query.to_owned(),
        sources,
        named: !named.is_empty(),
    })
}

/// Asks every source about every target, all at once, with a spinner.
///
/// Removing looks at installed packages, which are the same for every name, so
/// each source is only asked once.
fn look_up(engine: &Engine, targets: &[Target], change: Change) -> Vec<Vec<QueryResult>> {
    let lookup = change.lookup();
    let searchable = |target: &Target| -> Sources {
        target
            .sources
            .iter()
            .filter(|m| m.supports(lookup))
            .cloned()
            .collect()
    };
    // One query per job: a search term (or none, for installed packages) and its sources.
    let jobs: Vec<(Option<String>, Sources)> = match change {
        Change::Install => targets
            .iter()
            .map(|t| (Some(t.query.clone()), searchable(t)))
            .collect(),
        Change::Remove => {
            let mut union: Sources = Vec::new();
            for manager in targets.iter().flat_map(searchable) {
                if !union.iter().any(|m| m.meta().id == manager.meta().id) {
                    union.push(manager);
                }
            }
            vec![(None, union)]
        }
    };

    let total: usize = jobs.iter().map(|(_, sources)| sources.len()).sum();
    let done = Arc::new(AtomicUsize::new(0));
    // Each source's name and how many of its answers are still to come.
    let mut counts: Vec<(String, usize)> = Vec::new();
    for manager in jobs.iter().flat_map(|(_, sources)| sources) {
        let name = &manager.meta().name;
        match counts.iter_mut().find(|(n, _)| n == name) {
            Some((_, count)) => *count += 1,
            None => counts.push((name.clone(), 1)),
        }
    }
    let waiting = Arc::new(Mutex::new(counts));
    let names: Vec<&str> = targets.iter().map(|t| t.query.as_str()).collect();
    let label = match change {
        Change::Install => format!("Looking for {}", names.join(", ")),
        Change::Remove => "Checking what's installed".to_owned(),
    };
    let spinner = {
        let done = Arc::clone(&done);
        let waiting = Arc::clone(&waiting);
        Spinner::start(move || {
            let count = done.load(Ordering::Relaxed);
            let pending = waiting
                .lock()
                .expect("never held across a panic")
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            format!("{label}  {count}/{total}  {pending}")
        })
    };
    let on_done = |manager: &dyn Manager| {
        done.fetch_add(1, Ordering::Relaxed);
        let mut waiting = waiting.lock().expect("never held across a panic");
        if let Some((_, count)) = waiting.iter_mut().find(|(n, _)| *n == manager.meta().name) {
            *count -= 1;
        }
        waiting.retain(|(_, count)| *count > 0);
    };
    let answers: Vec<Vec<QueryResult>> = thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|(query, sources)| {
                let operation = query
                    .clone()
                    .map_or(Operation::Installed, Operation::Search);
                let on_done = &on_done;
                scope.spawn(move || engine.query_many_with(sources, &operation, on_done))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("query_many_with catches query panics"))
            .collect()
    });
    drop(spinner);
    report_failures(&answers);

    match change {
        Change::Install => answers,
        Change::Remove => {
            let shared = answers.into_iter().next().unwrap_or_default();
            targets
                .iter()
                .map(|target| {
                    shared
                        .iter()
                        .filter(|(m, _)| target.sources.iter().any(|s| s.meta().id == m.meta().id))
                        .map(|(m, r)| (Arc::clone(m), clone_result(r)))
                        .collect()
                })
                .collect()
        }
    }
}

/// A copy of a shared answer; failures were already reported, so only their text is kept.
fn clone_result(result: &crate::Result<Vec<Package>>) -> crate::Result<Vec<Package>> {
    match result {
        Ok(list) => Ok(list.clone()),
        Err(err) => Err(crate::Error::InvalidInput(err.to_string())),
    }
}

/// Warns once about each source that couldn't be asked.
fn report_failures(answers: &[Vec<QueryResult>]) {
    let mut seen = BTreeSet::new();
    for (manager, result) in answers.iter().flatten() {
        if let Err(err) = result
            && seen.insert(manager.meta().id.clone())
        {
            let diagnosis = crate::diagnose::explain(err, &[]);
            output::warn(&format!(
                "couldn't ask {}: {}",
                manager.meta().name,
                diagnosis.headline()
            ));
        }
    }
}

/// Settles one target: by name, by preference, or by asking.
fn resolve(engine: &Engine, target: &Target, results: &[QueryResult], mode: &Mode) -> Resolved {
    let install = &engine.config().install;
    let query = target.query.as_str();
    let mut found = resolve::candidates(query, results, install);
    if mode.change == Change::Install && !target.named {
        found = resolve::first_tier(found, install);
    }
    let can_ask = prompt::interactive() && !engine.answers_yes();

    if found.is_empty() {
        // A source the user named may still know the name even if its search
        // (or list) didn't show it; let the source itself be the judge.
        if target.named
            && let [manager] = target.sources.as_slice()
        {
            return Resolved::Use(vec![Choice {
                manager: Arc::clone(manager),
                package: Package::named(query),
                query: query.to_owned(),
                why: "as given".to_owned(),
            }]);
        }
        return not_found(target, results, install, mode, can_ask);
    }

    if mode.change == Change::Install
        && let Some(have) = found.iter().find(|c| c.package.installed)
    {
        return Resolved::Done(format!(
            "{query} is already installed from {}",
            have.manager.meta().name
        ));
    }

    let decision = match resolve::decide(&found, install) {
        Decision::Preferred if mode.ask => Decision::Ask,
        Decision::Only if mode.ask && mode.change == Change::Install => Decision::Ask,
        other => other,
    };
    let why = match decision {
        Decision::Only => Some("only source".to_owned()),
        Decision::Preferred => Some("preferred".to_owned()),
        Decision::Ask if !can_ask && mode.change == Change::Install && engine.answers_yes() => {
            Some(format!("first of {} (--yes)", found.len()))
        }
        Decision::Ask => None,
    };
    if let Some(why) = why {
        return Resolved::Use(vec![choice(&found[0], query, &why)]);
    }
    if !can_ask {
        let sources: Vec<String> = found
            .iter()
            .map(|c| format!("{}:{}", c.source(), c.package.name))
            .collect();
        let hint = match mode.change {
            Change::Install => "; name one, or set `[install] prefer` in the config",
            Change::Remove => "; name the one to remove",
        };
        let place = match mode.change {
            Change::Install => "is in",
            Change::Remove => "is installed from",
        };
        return Resolved::Missing(format!(
            "{query} {place} {}: {}{hint}",
            plural(found.len(), "source"),
            sources.join(", ")
        ));
    }
    let (title, question) = match mode.change {
        Change::Install => (
            format!(
                "{BOLD}{query}{BOLD:#} is in {}",
                plural(found.len(), "source")
            ),
            "Install from?",
        ),
        Change::Remove => (
            format!(
                "{BOLD}{query}{BOLD:#} is installed from {}",
                plural(found.len(), "source")
            ),
            "Remove from?",
        ),
    };
    // Removing has no default: Enter skips rather than guessing.
    let (default, offer_all) = match mode.change {
        Change::Install => (Some(0), false),
        Change::Remove => (None, true),
    };
    match prompt::menu(&title, question, &found, default, offer_all) {
        Pick::One(index) => Resolved::Use(vec![choice(&found[index], query, "your choice")]),
        Pick::All => Resolved::Use(
            found
                .iter()
                .map(|c| choice(c, query, "your choice"))
                .collect(),
        ),
        Pick::Skip => Resolved::Skip,
        Pick::Quit => Resolved::Quit,
    }
}

/// No package is called `query`: offer the closest ones, or explain.
fn not_found(
    target: &Target,
    results: &[QueryResult],
    install: &crate::config::Install,
    mode: &Mode,
    can_ask: bool,
) -> Resolved {
    let query = target.query.as_str();
    let mut close = resolve::suggestions(query, results, install, 10);
    if mode.change == Change::Remove {
        // Everything installed is "related" to any query; keep real matches.
        close.retain(|c| c.matched >= Match::Contains);
    }
    let missing = match mode.change {
        Change::Install => format!("no source has a package called `{query}`"),
        Change::Remove => format!("nothing installed is called `{query}`"),
    };
    if close.is_empty() {
        return Resolved::Missing(missing);
    }
    if !can_ask {
        let names: Vec<String> = close
            .iter()
            .take(3)
            .map(|c| format!("{}:{}", c.source(), c.package.name))
            .collect();
        return Resolved::Missing(format!("{missing}; closest: {}", names.join(", ")));
    }
    let question = match mode.change {
        Change::Install => "Install which?",
        Change::Remove => "Remove which?",
    };
    let title = format!("No exact match for {BOLD}{query}{BOLD:#}. Did you mean:");
    match prompt::menu(&title, question, &close, None, false) {
        Pick::One(index) => Resolved::Use(vec![choice(&close[index], query, "your choice")]),
        Pick::Skip | Pick::All => Resolved::Skip,
        Pick::Quit => Resolved::Quit,
    }
}

fn choice(candidate: &Candidate, query: &str, why: &str) -> Choice {
    Choice {
        manager: Arc::clone(&candidate.manager),
        package: candidate.package.clone(),
        query: query.to_owned(),
        why: why.to_owned(),
    }
}

fn println_done(message: &str) {
    anstream::println!("{GOOD}✔{GOOD:#} {message}");
}

/// `:: Installing firefox → org.mozilla.firefox 128.0 from Flatpak · preferred`.
fn announce(choice: &Choice, change: Change) {
    let package = &choice.package;
    let name = if package.name.eq_ignore_ascii_case(&choice.query) {
        format!("{BOLD}{}{BOLD:#}", package.name)
    } else {
        format!("{} → {BOLD}{}{BOLD:#}", choice.query, package.name)
    };
    let version = package
        .version
        .as_deref()
        .map(|v| format!(" {DIM}{v}{DIM:#}"))
        .unwrap_or_default();
    let verb = match change {
        Change::Install => "Installing",
        Change::Remove => "Removing",
    };
    output::step(&format!(
        "{verb} {name}{version} from {} {DIM}· {}{DIM:#}",
        choice.manager.meta().name,
        choice.why
    ));
}

/// Gathers the choices per source, in the order sources were first chosen.
fn group(choices: Vec<Choice>) -> Vec<(Arc<dyn Manager>, Vec<String>)> {
    let mut groups: Vec<(Arc<dyn Manager>, Vec<String>)> = Vec::new();
    for choice in choices {
        let id = &choice.manager.meta().id;
        match groups.iter_mut().find(|(m, _)| m.meta().id == *id) {
            Some((_, names)) => {
                if !names.contains(&choice.package.name) {
                    names.push(choice.package.name);
                }
            }
            None => groups.push((choice.manager, vec![choice.package.name])),
        }
    }
    groups
}
