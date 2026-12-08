//! Runs one automation's steps, in order, on the service's worker thread.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use jiff::Timestamp;

use super::daemon::Event;
use super::{Paths, ToGui, ipc, notify};
use crate::automation::{Action, Outcome, Rule, RunContext, RunRecord, Source, StepResult, note};
use crate::diagnose::explain;
use crate::engine::{Engine, RunFailure};
use crate::exec::CancelToken;
use crate::human::plural;
use crate::manager::{CommandSpec, OpKind, Operation};

/// One run of a rule, prepared by the service loop.
pub(super) struct Job {
    pub(super) rule: Rule,
    pub(super) context: RunContext,
    /// The sources the rule is about, with what is known of their updates.
    pub(super) sources: Vec<Source>,
    pub(super) engine: Arc<Engine>,
}

/// What a run did, sent back to the service loop.
pub(super) struct Report {
    pub(super) rule: Rule,
    /// Sources as they stand after the run; fresh when `checked`.
    pub(super) sources: Vec<Source>,
    pub(super) checked: bool,
    pub(super) steps: Vec<StepResult>,
    pub(super) record: RunRecord,
}

/// Everything a run needs from the service besides the job.
pub(super) struct Worker {
    pub(super) paths: Paths,
    pub(super) config_path: PathBuf,
    pub(super) events: Sender<Event>,
}

impl Worker {
    #[allow(clippy::too_many_lines)]
    pub(super) fn run(&self, mut job: Job) -> Report {
        let at = Timestamp::now();
        let log_path = self
            .paths
            .logs()
            .join(format!("{}-{}.log", at.as_second(), job.rule.id));
        let mut log = Log::new(log_path);
        let mut sources = std::mem::take(&mut job.sources);
        let mut checked = job.context == RunContext::Updates;
        let mut steps: Vec<StepResult> = Vec::new();
        let mut problems: Vec<String> = Vec::new();
        let mut summary: Vec<String> = Vec::new();
        let mut halted = false;

        for action in &job.rule.then {
            match action {
                Action::Check => {
                    let found = check(&job.engine, &mut sources, &mut problems);
                    summary.push(match found {
                        0 => "no updates".to_owned(),
                        n => format!("{} found", plural(n, "update")),
                    });
                    checked = true;
                }
                Action::Upgrade | Action::Refresh | Action::Clean if !halted => {
                    let kind = match action {
                        Action::Upgrade => OpKind::Upgrade,
                        Action::Refresh => OpKind::Refresh,
                        _ => OpKind::Clean,
                    };
                    let targets: Vec<&Source> = sources
                        .iter()
                        .filter(|s| job.engine.manager(&s.id).is_ok_and(|m| m.supports(kind)))
                        .filter(|s| kind != OpKind::Upgrade || !checked || !s.updates.is_empty())
                        .collect();
                    if targets.is_empty() {
                        summary.push(format!("nothing to {kind}"));
                        continue;
                    }
                    let results = self.task(&job.engine, kind, &targets, &mut log);
                    halted = results.iter().any(|r| r.outcome != Outcome::Succeeded);
                    problems.extend(
                        results
                            .iter()
                            .filter_map(|r| r.problem.as_ref().map(|p| format!("{}: {p}", r.name))),
                    );
                    summary.push(format!(
                        "{} {}",
                        match kind {
                            OpKind::Upgrade => "updated",
                            OpKind::Refresh => "refreshed",
                            _ => "cleaned",
                        },
                        names(&targets)
                    ));
                    steps.extend(results);
                }
                Action::Run(command) if !halted => {
                    let ok = run_command(&job, command, &sources, &mut log);
                    if let Err(problem) = ok {
                        problems.push(problem);
                        halted = true;
                    }
                    summary.push(format!("ran `{command}`"));
                }
                Action::Notify => {
                    let note = note(&job.rule, &job.context, &sources, checked, &steps);
                    notify::show(&note, &self.events);
                    summary.push("notified".to_owned());
                }
                Action::Open => {
                    open_gui(
                        &self.paths,
                        &self.config_path,
                        ToGui::Show {
                            page: ipc::Page::Current,
                        },
                    );
                }
                _ => summary.push(format!("skipped “{}”", action.label())),
            }
        }

        let outcome = if steps.iter().any(|s| s.outcome == Outcome::Stopped) {
            Outcome::Stopped
        } else if problems.is_empty() {
            Outcome::Succeeded
        } else {
            Outcome::Failed
        };
        let mut summary = summary.join(", ");
        if let Some(first) = summary.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        Report {
            record: RunRecord {
                at,
                rule: job.rule.id.clone(),
                name: job.rule.title(),
                outcome,
                summary,
                problems,
                log: log.finish(),
            },
            rule: job.rule,
            sources,
            checked,
            steps,
        }
    }

    /// Runs `kind` on each target in turn while holding the task lock.
    fn task(
        &self,
        engine: &Engine,
        kind: OpKind,
        targets: &[&Source],
        log: &mut Log,
    ) -> Vec<StepResult> {
        let lock = self.paths.task_lock();
        if lock.is_busy() {
            log.line("Waiting for a task started in the app to finish...");
        }
        // Without a lock file (an odd runtime directory), run anyway rather than never.
        let _guard = lock.acquire();
        let task = engine.task();
        let operation = match kind {
            OpKind::Upgrade => Operation::Upgrade,
            OpKind::Refresh => Operation::Refresh,
            _ => Operation::Clean,
        };
        let mut results = Vec::new();
        for source in targets {
            let mut result = StepResult {
                source: source.id.clone(),
                name: source.name.clone(),
                kind,
                outcome: Outcome::Succeeded,
                problem: None,
            };
            log.line(&format!("==> {}", source.name));
            let outcome = match engine.plan(&source.id, operation.clone()) {
                Ok(plan) => {
                    for command in engine.describe(&plan) {
                        log.line(&format!("$ {command}"));
                    }
                    task.run_watched(&plan, &CancelToken::default(), &mut |line| {
                        log.line(&line.text);
                    })
                }
                Err(error) => Err(RunFailure {
                    error,
                    tail: Vec::new(),
                }),
            };
            if let Err(failure) = outcome {
                log.line(&format!("error: {}", failure.error));
                result.outcome = Outcome::Failed;
                result.problem = Some(failure.diagnosis().headline().to_owned());
            }
            log.line("");
            results.push(result);
        }
        results
    }
}

/// Runs a user's shell command, describing the run in its environment.
fn run_command(job: &Job, command: &str, sources: &[Source], log: &mut Log) -> Result<(), String> {
    let ids: Vec<&str> = sources.iter().map(|s| s.id.as_str()).collect();
    let updates: usize = sources.iter().map(|s| s.updates.len()).sum();
    let spec = CommandSpec::native_shell(command)
        .env("UPGR_RULE", &job.rule.id)
        .env("UPGR_SOURCES", ids.join(","))
        .env("UPGR_UPDATES", updates.to_string());
    log.line(&format!("$ {command}"));
    let mut last = String::new();
    let result = job
        .engine
        .runner()
        .run_streaming(&spec, &CancelToken::default(), &mut |line| {
            last.clone_from(&line.text);
            log.line(&line.text);
        });
    log.line("");
    result.map_err(|err| {
        log.line(&format!("error: {err}"));
        if last.is_empty() {
            format!("`{command}` failed")
        } else {
            format!("`{command}` failed: {last}")
        }
    })
}

/// Asks each source for updates, storing them on the sources; returns the total.
fn check(engine: &Engine, sources: &mut [Source], problems: &mut Vec<String>) -> usize {
    let managers: Vec<_> = sources
        .iter()
        .filter_map(|s| engine.manager(&s.id).ok())
        .filter(|m| m.supports(OpKind::Updates))
        .cloned()
        .collect();
    for (manager, result) in engine.query_many(&managers, &Operation::Updates) {
        let Some(source) = sources.iter_mut().find(|s| s.id == manager.meta().id) else {
            continue;
        };
        match result {
            Ok(updates) => source.updates = updates,
            Err(err) => problems.push(format!(
                "{}: couldn't check for updates ({})",
                source.name,
                explain(&err, &[]).headline()
            )),
        }
    }
    sources.iter().map(|s| s.updates.len()).sum()
}

fn names(sources: &[&Source]) -> String {
    let names: Vec<&str> = sources.iter().map(|s| s.name.as_str()).collect();
    names.join(", ")
}

/// A log file created on first write.
struct Log {
    path: PathBuf,
    file: Option<BufWriter<File>>,
}

impl Log {
    fn new(path: PathBuf) -> Self {
        Self { path, file: None }
    }

    fn line(&mut self, text: &str) {
        if self.file.is_none() {
            if let Some(dir) = self.path.parent() {
                fs::create_dir_all(dir).ok();
            }
            self.file = File::create(&self.path).ok().map(BufWriter::new);
        }
        if let Some(file) = &mut self.file {
            writeln!(file, "{text}").ok();
        }
    }

    fn finish(self) -> Option<PathBuf> {
        let mut file = self.file?;
        file.flush().ok();
        Some(self.path)
    }
}

/// Brings up the app window: tells a running one, or starts one and tells it once it listens.
pub(super) fn open_gui(paths: &Paths, config_path: &Path, message: ToGui) {
    let socket = paths.gui_socket();
    if ipc::send(&socket, &message).is_ok() {
        return;
    }
    if !cfg!(feature = "gui") {
        tracing::warn!("this build has no window to open");
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut command = Command::new(exe);
    command
        .arg("gui")
        .arg("--config")
        .arg(config_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::exec::hide_console(&mut command);
    let spawned = command.spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(err) => {
            tracing::warn!("could not open the window: {err}");
            return;
        }
    };
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(15);
        let needs_message = !matches!(
            message,
            ToGui::Show {
                page: ipc::Page::Current
            }
        );
        while needs_message && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(250));
            if ipc::send(&socket, &message).is_ok() {
                break;
            }
        }
        child.wait().ok();
    });
}
