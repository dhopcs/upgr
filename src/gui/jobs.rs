//! Background work: queries and long-running tasks run on threads and report back through a channel.

use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use crate::Error;
use crate::diagnose::{Diagnosis, explain};
use crate::engine::{Engine, Plan};
use crate::exec::{CancelToken, Line};
use crate::manager::{Manager, OpKind, Operation, Package};

/// Keeps memory bounded for very chatty steps.
const MAX_LOG_LINES: usize = 20_000;

/// A message from a background thread to the UI thread.
pub(crate) enum Msg {
    Query {
        kind: OpKind,
        manager: String,
        generation: u64,
        result: Result<Vec<Package>, Failure>,
    },
    Preview {
        generation: u64,
        result: Result<Vec<Package>, Failure>,
    },
    Job(u64, JobEvent),
    Service(super::background::ServiceMsg),
}

/// Progress of a task.
pub(crate) enum JobEvent {
    StepStarted(usize),
    Line(usize, Line),
    StepFinished(usize, StepStatus),
    Finished,
}

/// Why something failed, in raw and plain-language form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    /// The full error, as written to logs.
    pub(crate) error: String,
    /// The command that failed, if a command ran at all.
    pub(crate) command: Option<String>,
    /// What went wrong, without the command line.
    pub(crate) message: String,
    pub(crate) diagnosis: Diagnosis,
}

impl Failure {
    pub(crate) fn new(error: &Error, output: &[&str]) -> Self {
        Self::explained(error, explain(error, output))
    }

    pub(crate) fn explained(error: &Error, diagnosis: Diagnosis) -> Self {
        let (command, message) = match error {
            Error::Failed { command, reason } => (Some(command.clone()), reason.clone()),
            other => (None, other.to_string()),
        };
        Self {
            error: error.to_string(),
            command,
            message,
            diagnosis,
        }
    }

    /// Everything known about the failure, for a hover tooltip.
    pub(crate) fn tooltip(&self) -> String {
        format!(
            "{}\n\n{}\n\n{}",
            self.diagnosis.headline(),
            self.diagnosis.advice,
            self.error
        )
    }
}

/// How one source's part of a task went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StepStatus {
    Waiting,
    Running,
    Done,
    Failed(Failure),
    Cancelled,
    Skipped,
}

impl StepStatus {
    pub(crate) fn is_failure(&self) -> bool {
        matches!(self, Self::Failed(_))
    }
}

/// One source's part of a task, with its own output.
pub(crate) struct Step {
    pub(crate) manager: String,
    pub(crate) name: String,
    pub(crate) commands: Vec<String>,
    pub(crate) status: StepStatus,
    pub(crate) log: Vec<Line>,
    started: Option<Instant>,
    finished: Option<Duration>,
}

impl Step {
    pub(crate) fn new(manager: &dyn Manager, commands: Vec<String>) -> Self {
        Self {
            manager: manager.meta().id.clone(),
            name: manager.meta().name.clone(),
            commands,
            status: StepStatus::Waiting,
            log: Vec::new(),
            started: None,
            finished: None,
        }
    }

    pub(crate) fn elapsed(&self) -> Option<Duration> {
        self.finished
            .or_else(|| self.started.map(|started| started.elapsed()))
    }
}

/// How a whole task ended up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobStatus {
    Running,
    Succeeded,
    /// Some steps failed; the rest still ran.
    Failed,
    Cancelled,
}

/// A task the user started, such as an upgrade or an install.
pub(crate) struct Job {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) steps: Vec<Step>,
    pub(crate) status: JobStatus,
    pub(crate) cancel: CancelToken,
    started: Instant,
    finished: Option<Duration>,
}

impl Job {
    pub(crate) fn new(id: u64, title: String, steps: Vec<Step>) -> Self {
        Self {
            id,
            title,
            steps,
            status: JobStatus::Running,
            cancel: CancelToken::default(),
            started: Instant::now(),
            finished: None,
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        self.status == JobStatus::Running
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.finished.unwrap_or_else(|| self.started.elapsed())
    }

    /// When the task finished, for "5 min ago" labels.
    pub(crate) fn ended_at(&self) -> Option<Instant> {
        self.finished.map(|elapsed| self.started + elapsed)
    }

    pub(crate) fn current(&self) -> Option<(usize, &Step)> {
        self.steps
            .iter()
            .enumerate()
            .find(|(_, step)| step.status == StepStatus::Running)
    }

    pub(crate) fn completed(&self) -> usize {
        self.steps
            .iter()
            .filter(|step| !matches!(step.status, StepStatus::Waiting | StepStatus::Running))
            .count()
    }

    pub(crate) fn failures(&self) -> usize {
        self.steps
            .iter()
            .filter(|step| step.status.is_failure())
            .count()
    }

    pub(crate) fn apply(&mut self, event: JobEvent) {
        match event {
            JobEvent::StepStarted(index) => {
                if let Some(step) = self.steps.get_mut(index) {
                    step.status = StepStatus::Running;
                    step.started = Some(Instant::now());
                }
            }
            JobEvent::Line(index, line) => {
                if let Some(step) = self.steps.get_mut(index) {
                    if step.log.len() >= MAX_LOG_LINES {
                        step.log.drain(..MAX_LOG_LINES / 10);
                    }
                    step.log.push(line);
                }
            }
            JobEvent::StepFinished(index, status) => {
                if let Some(step) = self.steps.get_mut(index) {
                    step.finished = step.started.map(|started| started.elapsed());
                    step.status = status;
                }
            }
            JobEvent::Finished => {
                for step in &mut self.steps {
                    if step.status == StepStatus::Waiting {
                        step.status = StepStatus::Skipped;
                    }
                }
                self.status = if self.steps.iter().any(|s| s.status == StepStatus::Cancelled) {
                    JobStatus::Cancelled
                } else if self.failures() > 0 {
                    JobStatus::Failed
                } else {
                    JobStatus::Succeeded
                };
                self.finished = Some(self.started.elapsed());
            }
        }
    }

    /// The whole task as plain text, one section per source.
    pub(crate) fn log_text(&self) -> String {
        let mut lines = Vec::new();
        for step in &self.steps {
            lines.push(format!("==> {}", step.name));
            lines.extend(step.commands.iter().map(|command| format!("$ {command}")));
            lines.extend(step.log.iter().map(|line| line.text.clone()));
            if let StepStatus::Failed(failure) = &step.status {
                lines.push(format!("error: {}", failure.error));
            }
            lines.push(String::new());
        }
        lines.join("\n")
    }
}

/// Sends messages to the UI thread and wakes it up.
#[derive(Clone)]
pub(crate) struct Mailbox {
    pub(crate) tx: Sender<Msg>,
    pub(crate) ctx: egui::Context,
}

impl Mailbox {
    fn send(&self, msg: Msg) {
        if self.tx.send(msg).is_ok() {
            self.ctx.request_repaint();
        }
    }

    /// Runs `work` on a background thread and delivers what it returns.
    pub(crate) fn spawn(&self, work: impl FnOnce() -> Msg + Send + 'static) {
        let mailbox = self.clone();
        thread::spawn(move || mailbox.send(work()));
    }

    /// Runs a query on a background thread.
    pub(crate) fn query(
        &self,
        engine: Arc<Engine>,
        manager: String,
        operation: Operation,
        generation: u64,
    ) {
        let mailbox = self.clone();
        thread::spawn(move || {
            let kind = operation.kind();
            let result = engine
                .query(&manager, operation)
                .map_err(|err| Failure::new(&err, &[]));
            mailbox.send(Msg::Query {
                kind,
                manager,
                generation,
                result,
            });
        });
    }

    /// Runs a query against a manager that is not registered, such as an unsaved custom source.
    pub(crate) fn preview(
        &self,
        engine: Arc<Engine>,
        manager: Arc<dyn Manager>,
        operation: Operation,
        generation: u64,
    ) {
        let mailbox = self.clone();
        thread::spawn(move || {
            let result = engine
                .query_with(manager.as_ref(), operation)
                .map_err(|err| Failure::new(&err, &[]));
            mailbox.send(Msg::Preview { generation, result });
        });
    }

    /// Runs `plans` one after another on a background thread, streaming their output.
    ///
    /// Step `i` of the job belongs to `plans[i]`. A failing plan does not stop the rest; cancelling does.
    /// They run as one engine task, so root is asked for once.
    /// The task lock is held throughout, so the background service never runs a task alongside.
    pub(crate) fn run(
        &self,
        engine: Arc<Engine>,
        id: u64,
        plans: Vec<Plan>,
        cancel: CancelToken,
        lock: crate::service::TaskLock,
    ) {
        let mailbox = self.clone();
        thread::spawn(move || {
            // Without a usable lock file, run anyway rather than never.
            let guard = lock.acquire().ok();
            let task = engine.task();
            let send = |event| mailbox.send(Msg::Job(id, event));
            for (index, plan) in plans.iter().enumerate() {
                send(JobEvent::StepStarted(index));
                let result = task.run_watched(plan, &cancel, &mut |line| {
                    send(JobEvent::Line(index, line));
                });
                let status = match result {
                    Ok(()) => StepStatus::Done,
                    Err(failure) if matches!(failure.error, Error::Cancelled) => {
                        StepStatus::Cancelled
                    }
                    Err(failure) => {
                        StepStatus::Failed(Failure::explained(&failure.error, failure.diagnosis()))
                    }
                };
                let cancelled = status == StepStatus::Cancelled;
                send(JobEvent::StepFinished(index, status));
                if cancelled {
                    break;
                }
            }
            // Gives up root before the task shows as finished.
            drop(task);
            send(JobEvent::Finished);
            drop(guard);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::Stream;
    use crate::manager::custom::{CustomManager, CustomManagerConfig};

    fn step(id: &str) -> Step {
        let manager = CustomManager::new(CustomManagerConfig {
            id: id.into(),
            commands: [(OpKind::Upgrade, "true".to_owned())].into(),
            ..CustomManagerConfig::default()
        })
        .unwrap();
        Step::new(&manager, vec!["true".into()])
    }

    fn line(text: impl Into<String>) -> Line {
        Line {
            stream: Stream::Stdout,
            text: text.into(),
        }
    }

    #[test]
    fn step_logs_are_bounded() {
        let mut job = Job::new(1, "t".into(), vec![step("a")]);
        for i in 0..MAX_LOG_LINES + 5 {
            job.apply(JobEvent::Line(0, line(i.to_string())));
        }
        assert!(job.steps[0].log.len() <= MAX_LOG_LINES);
        assert_eq!(
            job.steps[0].log.last().map(|l| l.text.clone()),
            Some((MAX_LOG_LINES + 4).to_string())
        );
    }

    #[test]
    fn job_status_follows_its_steps() {
        let mut job = Job::new(1, "t".into(), vec![step("a"), step("b"), step("c")]);
        job.apply(JobEvent::StepStarted(0));
        assert_eq!(job.current().map(|(index, _)| index), Some(0));
        job.apply(JobEvent::StepFinished(0, StepStatus::Done));
        job.apply(JobEvent::StepStarted(1));
        let failure = Failure::new(&Error::InvalidInput("boom".into()), &[]);
        job.apply(JobEvent::StepFinished(1, StepStatus::Failed(failure)));
        assert!(job.is_running());
        job.apply(JobEvent::Finished);
        assert_eq!(job.status, JobStatus::Failed);
        assert_eq!(job.failures(), 1);
        assert_eq!(job.steps[2].status, StepStatus::Skipped);
        assert_eq!(job.completed(), 3);
        assert!(job.log_text().contains("==> a\n$ true\n"));
        assert!(job.log_text().contains("error: boom"));
    }

    #[test]
    fn a_cancelled_step_cancels_the_job() {
        let mut job = Job::new(1, "t".into(), vec![step("a"), step("b")]);
        job.apply(JobEvent::StepStarted(0));
        job.apply(JobEvent::StepFinished(0, StepStatus::Cancelled));
        job.apply(JobEvent::Finished);
        assert_eq!(job.status, JobStatus::Cancelled);
        assert_eq!(job.steps[1].status, StepStatus::Skipped);
    }
}
