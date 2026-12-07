//! The service loop: schedules, events and the queue of automation runs.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, SystemTime};

use jiff::{Timestamp, ZonedDateTime};

use super::worker::{Job, Report, Worker, open_gui};
use super::{Page, Paths, ToDaemon, ToGui, ipc, notify, tray};
use crate::automation::{
    Action, Conditions, Env, NoteAction, Origin, Outcome, Rule, RunContext, Scope, Source, State,
    TaskEvent, Trigger, scope,
};
use crate::config::Config;
use crate::engine::{Engine, Frontend};
use crate::exec::CancelToken;
use crate::manager::{OpKind, Package};

/// How often schedules and the config file are looked at.
const TICK: Duration = Duration::from_secs(30);

/// Something the service loop reacts to.
pub(super) enum Event {
    /// A request over the socket, or from the tray menu.
    Remote(ToDaemon),
    /// Bring up the window on a page.
    Open(Page),
    /// Bring up the window to confirm upgrading these sources (all when empty).
    Review(Vec<String>),
    /// A notification or one of its buttons was clicked.
    Note(NoteAction),
    /// The worker finished a run.
    Done(Box<Report>),
    /// The worker dropped a queued run because the service is quitting.
    Skipped,
}

/// Runs the background service until asked to quit.
pub(crate) fn run(config_path: PathBuf) -> anyhow::Result<()> {
    let paths = Paths::detect();
    paths.ensure_runtime()?;
    let Some(listener) = ipc::bind(&paths.daemon_socket())? else {
        anstream::println!("upgr is already running in the background");
        return Ok(());
    };
    let config = Config::load(&config_path)?;
    if !config.background.enabled {
        tracing::info!(
            "background mode is off in the config; running anyway because it was asked for"
        );
    }

    // On Windows and macOS the tray needs this thread, so the service loop
    // runs on another.
    tray::run(move |host| serve(host, listener, paths, config_path, config))
}

/// The service loop, until asked to quit.
fn serve(
    host: tray::Host,
    listener: ipc::Listener,
    paths: Paths,
    config_path: PathBuf,
    config: Config,
) {
    notify::init(&paths);
    let (events, inbox) = mpsc::channel();
    let remote = events.clone();
    ipc::serve(listener, move |message: ToDaemon| {
        remote.send(Event::Remote(message)).ok();
    });

    // Set when quitting: the running task may finish, queued ones are dropped.
    let drain = CancelToken::default();
    let (jobs, queue) = mpsc::channel::<Job>();
    let worker = Worker {
        paths: paths.clone(),
        config_path: config_path.clone(),
        events: events.clone(),
    };
    let done = events.clone();
    let draining = drain.clone();
    thread::spawn(move || {
        for job in queue {
            let event = if draining.is_cancelled() {
                Event::Skipped
            } else {
                Event::Done(Box::new(worker.run(job)))
            };
            if done.send(event).is_err() {
                break;
            }
        }
    });

    let mut daemon = Daemon::new(paths, config_path, config, events, jobs, drain, host);
    daemon.startup();
    daemon.serve(&inbox);
}

struct Daemon {
    paths: Paths,
    config_path: PathBuf,
    config: Config,
    modified: Option<SystemTime>,
    engine: Arc<Engine>,
    state: State,
    /// Updates found by the last check, by source id.
    known: BTreeMap<String, Vec<Package>>,
    events: Sender<Event>,
    jobs: Sender<Job>,
    /// Titles of queued and running runs, in order.
    queue: Vec<String>,
    host: tray::Host,
    tray: Option<tray::Handle>,
    /// Showing the tray failed; tried again only after a reload.
    no_tray: bool,
    drain: CancelToken,
    quitting: bool,
}

impl Daemon {
    fn new(
        paths: Paths,
        config_path: PathBuf,
        config: Config,
        events: Sender<Event>,
        jobs: Sender<Job>,
        drain: CancelToken,
        host: tray::Host,
    ) -> Self {
        let mut state = State::load(&paths.state_file());
        state.sync_rules(&config.automations, Timestamp::now());
        let modified = modified(&config_path);
        let mut daemon = Self {
            engine: Arc::new(engine(&config)),
            paths,
            config_path,
            config,
            modified,
            state,
            known: BTreeMap::new(),
            events,
            jobs,
            queue: Vec::new(),
            host,
            tray: None,
            no_tray: false,
            drain,
            quitting: false,
        };
        daemon.sync_tray();
        daemon.save();
        daemon
    }

    fn serve(&mut self, inbox: &Receiver<Event>) {
        let mut last_tick = std::time::Instant::now();
        while !(self.quitting && self.queue.is_empty()) {
            match inbox.recv_timeout(TICK) {
                Ok(event) => self.handle(event),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if last_tick.elapsed() >= TICK {
                last_tick = std::time::Instant::now();
                self.tick();
            }
        }
        if let Some(tray) = self.tray.take() {
            tray.shutdown();
        }
        tracing::info!("stopped");
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Remote(message) => self.remote(message),
            Event::Open(page) => self.open(ToGui::Show { page }),
            Event::Review(sources) => self.open(ToGui::Review { sources }),
            Event::Note(action) => self.open(action.message()),
            Event::Done(report) => self.done(*report),
            Event::Skipped => {
                if !self.queue.is_empty() {
                    self.queue.remove(0);
                }
            }
        }
    }

    fn remote(&mut self, message: ToDaemon) {
        match message {
            ToDaemon::Ping => {}
            ToDaemon::Reload => self.reload(),
            ToDaemon::Check => {
                let rule = Rule {
                    id: "check-now".into(),
                    name: "Check for updates".into(),
                    enabled: true,
                    when: Trigger::Startup,
                    scope: Scope::All,
                    conditions: Conditions::default(),
                    then: vec![Action::Check],
                };
                let sources = self.sources();
                self.enqueue(rule, RunContext::Manual, sources);
            }
            ToDaemon::Run { rule } => {
                let Some(index) = self.config.automations.iter().position(|r| r.id == rule) else {
                    return;
                };
                let rules = &self.config.automations;
                let all = self.sources();
                let mut sources: Vec<Source> =
                    scope(rules, index, &all).into_iter().cloned().collect();
                let rule = rules[index].clone();
                if matches!(rule.when, Trigger::Updates { .. }) {
                    sources.retain(|s| !s.updates.is_empty());
                }
                self.state.rule_mut(&rule.id, Timestamp::now()).last_run = Some(Timestamp::now());
                self.enqueue(rule, RunContext::Manual, sources);
            }
            ToDaemon::Pause { paused } => {
                self.state.paused = paused;
                self.save();
                self.sync_tray();
            }
            ToDaemon::Finished { event } => self.finished(&event),
            ToDaemon::Quit => {
                self.quitting = true;
                self.drain.cancel();
                self.sync_tray();
            }
        }
    }

    fn open(&self, message: ToGui) {
        let paths = self.paths.clone();
        let config_path = self.config_path.clone();
        thread::spawn(move || open_gui(&paths, &config_path, message));
    }

    /// Runs startup rules and anything already due.
    fn startup(&mut self) {
        if !self.state.paused {
            for index in self.matching(|rule| rule.when == Trigger::Startup) {
                self.fire(index, RunContext::Startup, |_| true);
            }
        }
        self.tick();
    }

    /// Indices of the enabled rules that `wanted` picks.
    fn matching(&self, wanted: impl Fn(&Rule) -> bool) -> Vec<usize> {
        let rules = self.config.automations.iter().enumerate();
        rules
            .filter(|(_, rule)| rule.enabled && wanted(rule))
            .map(|(index, _)| index)
            .collect()
    }

    fn tick(&mut self) {
        if modified(&self.config_path) != self.modified {
            self.reload();
        }
        if self.state.paused || self.quitting {
            return;
        }
        let now = ZonedDateTime::now();
        let due = self.matching(|rule| {
            // Every rule was armed when the config was loaded.
            let memory = self.state.rules.get(&rule.id);
            let (last, armed) = memory.map_or((None, now.timestamp()), |m| (m.last_run, m.armed));
            rule.when.is_scheduled() && rule.when.is_due(last, armed, &now)
        });
        for index in due {
            self.fire(index, RunContext::Schedule, |_| true);
        }
    }

    /// Runs rule `index` for the sources in its scope that pass its conditions
    /// and `keep`. Gate conditions that fail leave a schedule due, to try again later.
    fn fire(&mut self, index: usize, context: RunContext, keep: impl Fn(&Source) -> bool) -> bool {
        let rule = self.config.automations[index].clone();
        let env = Env {
            now: ZonedDateTime::now(),
            plugged_in: super::plugged_in(),
        };
        if !rule.conditions.gate(&env) {
            return false;
        }
        let all = self.sources();
        let state = &self.state;
        let sources: Vec<Source> = scope(&self.config.automations, index, &all)
            .into_iter()
            .filter(|source| keep(source))
            .filter(|source| {
                rule.conditions
                    .accepts(source, &env, &|update| state.first_seen(update))
            })
            .cloned()
            .collect();
        let scheduled = matches!(context, RunContext::Schedule | RunContext::Startup);
        let memory = self.state.rule_mut(&rule.id, env.now.timestamp());
        // Event rules are about their sources; scheduled ones may just notify or run a command.
        let about_sources = !scheduled
            || rule.then.iter().any(|action| {
                matches!(
                    action,
                    Action::Check | Action::Upgrade | Action::Refresh | Action::Clean
                )
            });
        if sources.is_empty() && about_sources {
            if scheduled {
                // Nothing to do this time; wait for the next occurrence.
                memory.last_run = Some(env.now.timestamp());
                self.save();
            }
            return false;
        }
        memory.last_run = Some(env.now.timestamp());
        if matches!(rule.when, Trigger::Updates { .. }) {
            for source in &sources {
                memory.mark_seen(source);
            }
        }
        self.enqueue(rule, context, sources);
        true
    }

    fn enqueue(&mut self, rule: Rule, context: RunContext, sources: Vec<Source>) {
        self.queue.push(rule.title());
        let job = Job {
            rule,
            context,
            sources,
            engine: Arc::clone(&self.engine),
        };
        if self.jobs.send(job).is_err() {
            tracing::error!("the worker stopped");
        }
        self.save();
        self.sync_tray();
    }

    fn done(&mut self, report: Report) {
        if !self.queue.is_empty() {
            self.queue.remove(0);
        }
        for log in self.state.record(report.record.clone()) {
            fs::remove_file(log).ok();
        }
        let now = Timestamp::now();
        if report.checked {
            let fresh: Vec<Source> = report
                .sources
                .iter()
                .filter(|s| self.engine.manager(&s.id).is_ok())
                .cloned()
                .collect();
            for source in &fresh {
                self.known.insert(source.id.clone(), source.updates.clone());
            }
            self.state.checked(&fresh, now);
        }
        if !report.steps.is_empty() {
            let sources: Vec<String> = report.steps.iter().map(|s| s.source.clone()).collect();
            ipc::send(
                &self.paths.gui_socket(),
                &ToGui::Reload {
                    sources: sources.clone(),
                },
            )
            .ok();
            // A failed upgrade is retried at the next check rather than waiting for new updates.
            let failed: Vec<&str> = report
                .steps
                .iter()
                .filter(|s| s.outcome != Outcome::Succeeded)
                .map(|s| s.source.as_str())
                .collect();
            if let Some(memory) = self.state.rules.get_mut(&report.rule.id) {
                memory
                    .seen
                    .retain(|source, _| !failed.contains(&source.as_str()));
            }
            // Installed updates are gone; forget them until the next check says otherwise.
            for step in &report.steps {
                if step.kind == OpKind::Upgrade && step.outcome == Outcome::Succeeded {
                    self.known.remove(&step.source);
                    self.state.pending.insert(step.source.clone(), 0);
                }
            }
            self.finished(&TaskEvent {
                title: report.rule.title(),
                by: Origin::Automation,
                outcome: report.record.outcome,
                sources,
                problems: report.record.problems.clone(),
            });
        }
        if report.checked && !self.state.paused && !self.quitting {
            self.updates_found();
        }
        self.save();
        self.sync_tray();
    }

    /// Runs "updates are found" rules for what the last check found.
    fn updates_found(&mut self) {
        for index in self.matching(|rule| matches!(rule.when, Trigger::Updates { .. })) {
            let rule = &self.config.automations[index];
            let only_new = rule.when == (Trigger::Updates { only_new: true });
            let memory = self.state.rule_mut(&rule.id, Timestamp::now()).clone();
            self.fire(index, RunContext::Updates, |source| {
                !source.updates.is_empty() && (!only_new || memory.has_new(source))
            });
        }
    }

    /// Runs "a task finishes" rules for `event`.
    fn finished(&mut self, event: &TaskEvent) {
        if self.state.paused || self.quitting {
            return;
        }
        let reacts = |rule: &Rule| match &rule.when {
            Trigger::Finished { outcome, by } => {
                by.matches(event.by) && (outcome.is_empty() || outcome.contains(&event.outcome))
            }
            _ => false,
        };
        for index in self.matching(reacts) {
            self.fire(index, RunContext::Finished(event.clone()), |source| {
                event.sources.contains(&source.id)
            });
        }
    }

    fn reload(&mut self) {
        self.modified = modified(&self.config_path);
        match Config::load(&self.config_path) {
            Ok(config) => {
                self.engine = Arc::new(engine(&config));
                self.state.sync_rules(&config.automations, Timestamp::now());
                self.config = config;
                self.no_tray = false;
                self.known.retain(|id, _| self.engine.manager(id).is_ok());
                self.sync_tray();
                self.save();
                tracing::info!("reloaded {}", self.config_path.display());
            }
            Err(err) => tracing::warn!("keeping the previous config: {err}"),
        }
    }

    /// Every active source, with what is known of its updates.
    fn sources(&self) -> Vec<Source> {
        self.engine
            .active()
            .map(|manager| {
                let updates = self.known.get(&manager.meta().id).cloned();
                Source::new(manager.as_ref(), updates.unwrap_or_default())
            })
            .collect()
    }

    fn sync_tray(&mut self) {
        let status = tray::Status {
            updates: self.state.pending_total(),
            last_check: self.state.last_check,
            busy: self.queue.first().cloned(),
            paused: self.state.paused,
            quitting: self.quitting,
        };
        match (&self.tray, self.config.background.tray) {
            (Some(handle), true) => handle.update(status),
            (Some(_), false) => {
                if let Some(handle) = self.tray.take() {
                    handle.shutdown();
                }
            }
            (None, true) if !self.no_tray => {
                self.tray = tray::spawn(&self.host, self.events.clone(), status);
                self.no_tray = self.tray.is_none();
            }
            (None, _) => {}
        }
    }

    fn save(&self) {
        if let Err(err) = self.state.save(&self.paths.state_file()) {
            tracing::warn!("could not save state: {err}");
        }
    }
}

fn engine(config: &Config) -> Engine {
    Engine::detect(config.clone(), Frontend::Graphical).unwrap_or_else(|err| {
        tracing::warn!("could not load package sources: {err}");
        Engine::new(
            config.clone(),
            crate::manager::Registry::default(),
            Frontend::Graphical,
        )
    })
}

fn modified(path: &std::path::Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}
