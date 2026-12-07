//! The window's side of the background service: its status, requests from the
//! tray and notifications, and telling it about tasks that finished here.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use egui::{UserAttentionType, ViewportCommand};

use super::app::{Action, App, Notice, Request};
use super::jobs::{JobStatus, Mailbox, Msg, StepStatus};
use super::state::View;
use crate::automation::{Origin, Outcome, Source, State, TaskEvent};
use crate::manager::OpKind;
use crate::service::{self, Page, Paths, TaskLock, ToDaemon, ToGui, ipc};

/// How often the Automations page looks at the service.
const POLL: Duration = Duration::from_secs(2);

/// Something to ask of the background service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ServiceAction {
    Start,
    Pause(bool),
    CheckNow,
    /// Runs an automation now, by id.
    Run(String),
    /// Opens the log of an automatic run.
    OpenLog(PathBuf),
}

/// News about the background service, from a worker thread. Talking to it can
/// take up to the socket timeout, so it never happens on the UI thread.
pub(crate) enum ServiceMsg {
    /// The result of a ping, and its state file if it changed since `modified`.
    Status {
        running: bool,
        state: Option<(State, Option<SystemTime>)>,
    },
    /// A request finished: what to tell the user, or what went wrong.
    Replied(Result<Option<String>, String>),
    /// Applying the saved background settings failed.
    ApplyFailed(String),
}

/// The background service as the window sees it.
pub(crate) struct Service {
    pub(crate) paths: Paths,
    pub(crate) lock: TaskLock,
    /// Whether it answered the last ping.
    pub(crate) running: bool,
    /// Its memory: last runs, pause and recent history.
    pub(crate) state: State,
    state_modified: Option<SystemTime>,
    polled: Option<Instant>,
    /// A status check is on its way.
    checking: bool,
    /// Whether the last frame showed the Automations page.
    on_page: bool,
    remote: Option<Receiver<ToGui>>,
    /// The automation open for editing.
    pub(crate) open: Option<usize>,
}

impl Service {
    pub(crate) fn new(paths: Paths) -> Self {
        Self {
            lock: paths.task_lock(),
            paths,
            running: false,
            state: State::default(),
            state_modified: None,
            polled: None,
            checking: false,
            on_page: false,
            remote: None,
            open: None,
        }
    }

    fn refresh(&mut self, mailbox: &Mailbox) {
        self.polled = Some(Instant::now());
        if self.checking {
            return;
        }
        self.checking = true;
        let paths = self.paths.clone();
        let known = self.state_modified;
        mailbox.spawn(move || {
            let running = service::is_running(&paths);
            let file = paths.state_file();
            let modified = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
            let state = (modified != known).then(|| (State::load(&file), modified));
            Msg::Service(ServiceMsg::Status { running, state })
        });
    }
}

impl App {
    /// Uses `paths` for the service's sockets and files instead of the user's own.
    #[must_use]
    pub fn with_service_paths(mut self, paths: Paths) -> Self {
        self.service = Service::new(paths);
        self
    }

    /// Accepts requests from the tray and notifications on `listener`.
    pub(crate) fn listen(&mut self, listener: ipc::Listener) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.mailbox.ctx.clone();
        ipc::serve(listener, move |message: ToGui| {
            if tx.send(message).is_ok() {
                ctx.request_repaint();
            }
        });
        self.service.remote = Some(rx);
    }

    /// Handles requests from the service and keeps its status fresh on the Automations page.
    pub(super) fn poll_service(&mut self, ctx: &egui::Context) {
        while let Some(message) = self
            .service
            .remote
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.remote(ctx, message);
        }
        let on_page = self.view == View::Automations;
        let arrived = on_page && !self.service.on_page;
        self.service.on_page = on_page;
        if !on_page && self.service.polled.is_some() {
            return;
        }
        if arrived || self.service.polled.is_none_or(|at| at.elapsed() >= POLL) {
            self.service.refresh(&self.mailbox);
        }
        if on_page {
            ctx.request_repaint_after(POLL);
        }
    }

    fn remote(&mut self, ctx: &egui::Context, message: ToGui) {
        let focus = || {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                UserAttentionType::Informational,
            ));
        };
        match message {
            ToGui::Show { page } => {
                focus();
                let view = match page {
                    Page::Current => None,
                    Page::Updates => Some(View::Updates),
                    Page::Activity => Some(View::Activity),
                    Page::Automations => Some(View::Automations),
                };
                if let Some(view) = view {
                    self.actions.push(Action::Navigate(view));
                }
            }
            ToGui::Review { sources } => {
                focus();
                let (ids, title) = if sources.is_empty() {
                    let ids = self
                        .engine
                        .targets(OpKind::Upgrade)
                        .iter()
                        .map(|m| m.meta().id.clone())
                        .collect();
                    (ids, "Update everything".to_owned())
                } else {
                    (sources, "Install updates".to_owned())
                };
                self.actions.push(Action::Navigate(View::Updates));
                self.actions
                    .push(Action::Request(Request::upgrade(ids, title)));
            }
            ToGui::Reload { sources } => {
                for id in sources {
                    self.load(OpKind::Installed, Some(&id));
                    self.load(OpKind::Updates, Some(&id));
                }
                self.service.polled = None;
            }
            ToGui::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
        }
    }

    /// Tells the service a task finished here, for "a task finishes" automations.
    pub(super) fn report_finished(&mut self, id: u64) {
        if !self.service.running && !self.config.background.enabled {
            return;
        }
        let Some(job) = self.tasks.jobs.iter().find(|job| job.id == id) else {
            return;
        };
        let outcome = match job.status {
            JobStatus::Succeeded => Outcome::Succeeded,
            JobStatus::Failed => Outcome::Failed,
            JobStatus::Cancelled => Outcome::Stopped,
            JobStatus::Running => return,
        };
        let event = TaskEvent {
            title: job.title.clone(),
            by: Origin::Me,
            outcome,
            sources: job.steps.iter().map(|step| step.manager.clone()).collect(),
            problems: job
                .steps
                .iter()
                .filter_map(|step| match &step.status {
                    StepStatus::Failed(failure) => {
                        Some(format!("{}: {}", step.name, failure.diagnosis.headline()))
                    }
                    _ => None,
                })
                .collect(),
        };
        let socket = self.service.paths.daemon_socket();
        thread::spawn(move || ipc::send(&socket, &ToDaemon::Finished { event }).ok());
    }

    /// Starts, stops or reloads the service to match the saved config.
    pub(super) fn apply_background(&mut self) {
        let paths = self.service.paths.clone();
        let config = self.config.clone();
        let config_path = self.config_path.clone();
        self.mailbox.spawn(move || {
            let message = match service::apply(&paths, &config, &config_path) {
                Ok(()) => ServiceMsg::Replied(Ok(None)),
                Err(err) => ServiceMsg::ApplyFailed(format!(
                    "Could not update the background service: {err}"
                )),
            };
            Msg::Service(message)
        });
    }

    pub(super) fn service_action(&mut self, action: ServiceAction) {
        let paths = self.service.paths.clone();
        let config_path = self.config_path.clone();
        let socket = paths.daemon_socket();
        let title = |rule: &str| {
            let rule = self.config.automations.iter().find(|r| r.id == rule);
            rule.map(crate::automation::Rule::title).unwrap_or_default()
        };
        let request: Box<dyn FnOnce() -> std::io::Result<Option<String>> + Send> = match action {
            ServiceAction::Start => {
                Box::new(move || service::start(&paths, &config_path).map(|()| None))
            }
            ServiceAction::Pause(paused) => {
                Box::new(move || ipc::send(&socket, &ToDaemon::Pause { paused }).map(|()| None))
            }
            ServiceAction::CheckNow => Box::new(move || {
                ipc::send(&socket, &ToDaemon::Check)
                    .map(|()| Some("Checking for updates in the background…".to_owned()))
            }),
            ServiceAction::Run(rule) => {
                let done = format!("Running “{}” in the background…", title(&rule));
                Box::new(move || ipc::send(&socket, &ToDaemon::Run { rule }).map(|()| Some(done)))
            }
            ServiceAction::OpenLog(path) => Box::new(move || {
                let opener = if cfg!(windows) {
                    "explorer"
                } else if cfg!(target_os = "macos") {
                    "open"
                } else {
                    "xdg-open"
                };
                std::process::Command::new(opener)
                    .arg(path)
                    .spawn()
                    .map(|_| None)
            }),
        };
        self.mailbox.spawn(move || {
            let reply = request().map_err(|err| format!("The background service: {err}"));
            Msg::Service(ServiceMsg::Replied(reply))
        });
    }

    /// Takes in what a worker thread learned about the service.
    pub(super) fn service_message(&mut self, message: ServiceMsg) {
        match message {
            ServiceMsg::Status { running, state } => {
                self.service.checking = false;
                self.service.running = running;
                if let Some((state, modified)) = state {
                    self.service.state = state;
                    self.service.state_modified = modified;
                }
                return;
            }
            ServiceMsg::Replied(Ok(Some(text))) => self.notice = Some(Notice::info(text)),
            ServiceMsg::Replied(Ok(None)) => {}
            ServiceMsg::Replied(Err(text)) => self.notice = Some(Notice::error(text)),
            ServiceMsg::ApplyFailed(text) => self.settings_page.error = Some(text),
        }
        // Whatever was asked probably changed its status.
        self.service.polled = None;
    }

    /// Active sources, for working out which ones each rule covers.
    pub(super) fn automation_sources(&self) -> Vec<Source> {
        self.engine
            .active()
            .map(|manager| Source::new(manager.as_ref(), Vec::new()))
            .collect()
    }
}
