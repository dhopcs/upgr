//! Application state, actions and the frame-level layout.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use egui::{CentralPanel, Frame, Key, KeyboardShortcut, Margin, Modifiers, Panel, Ui};

use super::icons;
use super::jobs::{Job, JobStatus, Mailbox, Msg, Step};
use super::state::{Preview, Store, View};
use super::theme::{self, rgb};
use super::views::SetupStep;
use crate::config::{Config, Palette, ThemeConfig, unique_id};
use crate::engine::{Engine, Frontend, Plan};
use crate::human::plural;
use crate::manager::custom::{CustomManager, CustomManagerConfig};
use crate::manager::git::{self, GitRepoConfig, GitSource};
use crate::manager::release::{ReleaseConfig, ReleaseSource};
use crate::manager::{OpKind, Operation, Registry};

/// Builds an engine for a configuration; swapped out in tests to avoid detecting real managers.
pub type EngineFactory = Box<dyn Fn(Config) -> crate::Result<Engine>>;

/// Something the user asked for, applied after the frame is drawn.
pub(super) enum Action {
    Navigate(View),
    Browse(String),
    CheckUpdates,
    Search,
    Request(Request),
    Confirm,
    Dismiss,
    Cancel(u64),
    ClearFinished,
    /// Opens a task in Activity, optionally at one of its steps.
    ShowJob(u64, Option<usize>),
    /// Adds a source of the user's own in Settings and opens it.
    New(NewSource),
    /// Fills in the selected repository's build and install steps from its directory.
    SuggestSteps,
    /// Test-runs the custom source being edited.
    Preview,
    Save,
    Revert,
    /// Saves the setup guide's choices and closes it.
    FinishSetup,
    /// Starts, stops or asks something of the background service.
    Service(super::background::ServiceAction),
}

/// What the New menu on the Custom sources tab can add.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NewSource {
    Commands,
    /// A working command source to learn from.
    Example,
    Repo,
    Release,
}

/// A source of the user's own, by its place in the draft config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OwnSource {
    Custom(usize),
    Repo(usize),
    Release(usize),
}

impl OwnSource {
    fn exists(self, config: &Config) -> bool {
        match self {
            Self::Custom(index) => index < config.custom.len(),
            Self::Repo(index) => index < config.git.len(),
            Self::Release(index) => index < config.release.len(),
        }
    }

    /// The top of the list, if there is anything in it.
    fn first(config: &Config) -> Option<Self> {
        [Self::Custom(0), Self::Repo(0), Self::Release(0)]
            .into_iter()
            .find(|source| source.exists(config))
    }

    /// `selected` if it is still there, or the top of the list.
    pub(super) fn settle(selected: Option<Self>, config: &Config) -> Option<Self> {
        selected
            .filter(|source| source.exists(config))
            .or_else(|| Self::first(config))
    }
}

/// A change that needs the user's confirmation before it runs.
pub(super) struct Request {
    pub(super) title: String,
    pub(super) verb: &'static str,
    pub(super) danger: bool,
    pub(super) items: Vec<(String, Operation)>,
}

impl Request {
    pub(super) fn upgrade(ids: Vec<String>, title: String) -> Self {
        Self {
            title,
            verb: "Update",
            danger: false,
            items: ids.into_iter().map(|id| (id, Operation::Upgrade)).collect(),
        }
    }

    pub(super) fn install(id: &str, name: &str) -> Self {
        Self {
            title: format!("Install {name}"),
            verb: "Install",
            danger: false,
            items: vec![(id.to_owned(), Operation::Install(vec![name.to_owned()]))],
        }
    }

    pub(super) fn remove(id: &str, name: &str) -> Self {
        Self {
            title: format!("Remove {name}"),
            verb: "Remove",
            danger: true,
            items: vec![(id.to_owned(), Operation::Remove(vec![name.to_owned()]))],
        }
    }
}

/// A planned change shown in the confirmation dialog.
pub(super) struct Confirm {
    pub(super) title: String,
    pub(super) verb: &'static str,
    pub(super) danger: bool,
    pub(super) plans: Vec<Plan>,
    pub(super) commands: Vec<String>,
}

/// A transient message in the status bar.
pub(super) struct Notice {
    pub(super) text: String,
    pub(super) error: bool,
    /// The task the message is about, linked to its details.
    pub(super) job: Option<u64>,
}

impl Notice {
    pub(super) fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            error: false,
            job: None,
        }
    }

    pub(super) fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            error: true,
            job: None,
        }
    }
}

/// Tabs on the settings page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsTab {
    General,
    Appearance,
    Sources,
    Custom,
}

/// What the Updates, Discover and Installed pages are showing.
#[derive(Default)]
pub(super) struct Browse {
    /// The search box.
    pub(super) query: String,
    /// The query the current results are for.
    pub(super) searched: String,
    /// The Installed page's filter box.
    pub(super) filter: String,
    /// Only this source's packages, by id.
    pub(super) source: Option<String>,
    pub(super) focus_search: bool,
}

/// Tasks started in this window, and which one Activity shows.
#[derive(Default)]
pub(super) struct Tasks {
    pub(super) jobs: Vec<Job>,
    pub(super) selected_job: Option<u64>,
    /// The step shown in Activity; `None` shows every step's output.
    pub(super) selected_step: Option<usize>,
    /// The task whose Stop button is asking for confirmation.
    pub(super) confirm_stop: Option<u64>,
}

/// The settings page's own state, beside the draft config it edits.
pub(super) struct SettingsPage {
    pub(super) tab: SettingsTab,
    /// Why the last save failed.
    pub(super) error: Option<String>,
    /// The source open on the Custom sources tab.
    pub(super) selected: Option<OwnSource>,
    /// The trial run of the source being edited.
    pub(super) preview_kind: OpKind,
    pub(super) preview_query: String,
    pub(super) preview: Option<Preview>,
}

impl Default for SettingsPage {
    fn default() -> Self {
        Self {
            tab: SettingsTab::General,
            error: None,
            selected: None,
            preview_kind: OpKind::Installed,
            preview_query: String::new(),
            preview: None,
        }
    }
}

/// Closing the window while a task runs.
#[derive(Default)]
pub(super) struct Quit {
    /// Asking whether to stop the task.
    pub(super) prompt: bool,
    /// The user chose to close anyway.
    pub(super) anyway: bool,
}

/// The upgr window.
pub struct App {
    pub(super) mailbox: Mailbox,
    rx: Receiver<Msg>,
    factory: EngineFactory,
    pub(super) engine: Arc<Engine>,
    pub(super) config: Config,
    pub(super) draft: Config,
    pub(super) config_path: PathBuf,
    applied_theme: Option<ThemeConfig>,
    pub(super) palette: Palette,
    pub(super) view: View,
    pub(super) store: Store,
    pub(super) browse: Browse,
    pub(super) tasks: Tasks,
    pub(super) settings_page: SettingsPage,
    pub(super) quit: Quit,
    pub(super) confirm: Option<Confirm>,
    pub(super) notice: Option<Notice>,
    pub(super) checked_at: Option<Instant>,
    pub(super) actions: Vec<Action>,
    /// The open page of the first-launch setup guide.
    pub(super) setup: Option<SetupStep>,
    /// The background service, as seen from the window.
    pub(super) service: super::background::Service,
    next_id: u64,
}

impl App {
    /// Creates the app and starts loading package lists.
    pub fn new(
        ctx: egui::Context,
        config: Config,
        config_path: PathBuf,
        factory: EngineFactory,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut notice = None;
        let engine = factory(config.clone()).unwrap_or_else(|err| {
            notice = Some(Notice::error(format!(
                "Could not load package sources: {err}"
            )));
            Engine::new(config.clone(), Registry::default(), Frontend::Graphical)
        });
        let mut app = Self {
            mailbox: Mailbox { tx, ctx },
            rx,
            factory,
            engine: Arc::new(engine),
            palette: config.ui.palette(),
            draft: config.clone(),
            config,
            config_path,
            applied_theme: None,
            view: View::Overview,
            store: Store::default(),
            browse: Browse::default(),
            tasks: Tasks::default(),
            settings_page: SettingsPage::default(),
            quit: Quit::default(),
            confirm: None,
            notice,
            checked_at: None,
            actions: Vec::new(),
            setup: None,
            service: super::background::Service::new(crate::service::Paths::detect()),
            next_id: 0,
        };
        app.load(OpKind::Installed, None);
        if app.config.general.check_on_start {
            app.load(OpKind::Updates, None);
        }
        app
    }

    /// Draws one frame.
    pub fn show(&mut self, ui: &mut Ui) {
        self.receive();
        self.poll_service(ui.ctx());
        self.apply_theme(ui.ctx());
        self.shortcuts(ui);

        // The bottom margin matches the status bar's, so their text sits level.
        let sidebar = Frame::new()
            .fill(rgb(self.palette.surface))
            .inner_margin(Margin {
                left: 10,
                right: 10,
                top: 14,
                bottom: 6,
            });
        Panel::left("sidebar")
            .resizable(false)
            .exact_size(204.0)
            .frame(sidebar)
            .show(ui, |ui| self.sidebar(ui));
        Panel::bottom("status")
            .frame(
                Frame::new()
                    .fill(rgb(self.palette.surface))
                    // Same sides as the page, so the status text lines up with its content.
                    .inner_margin(Margin::symmetric(24, 6)),
            )
            .show(ui, |ui| self.status_bar(ui));
        let page = Frame::new()
            .fill(rgb(self.palette.background))
            .inner_margin(Margin::symmetric(24, 18));
        CentralPanel::default().frame(page).show(ui, |ui| {
            self.header(ui);
            match self.view {
                View::Overview => self.overview(ui),
                View::Updates => self.updates(ui),
                View::Discover => self.discover(ui),
                View::Installed => self.installed(ui),
                View::Activity => self.activity(ui),
                View::Automations => self.automations(ui),
                View::Settings => self.settings(ui),
            }
        });
        self.confirm_modal(ui.ctx());
        self.setup_modal(ui.ctx());
        self.guard_close(ui.ctx());

        for action in std::mem::take(&mut self.actions) {
            self.dispatch(action);
        }
    }

    fn receive(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Query {
                    kind,
                    manager,
                    generation,
                    result,
                } => {
                    self.store.finish(kind, &manager, generation, result);
                    if kind == OpKind::Updates && !self.any_loading(OpKind::Updates) {
                        self.checked_at = Some(Instant::now());
                    }
                }
                Msg::Preview { generation, result } => {
                    if let Some(preview) = &mut self.settings_page.preview
                        && preview.generation == generation
                    {
                        preview.result = Some(result);
                    }
                }
                Msg::Service(message) => self.service_message(message),
                Msg::Job(id, event) => {
                    let Some(job) = self.tasks.jobs.iter_mut().find(|job| job.id == id) else {
                        continue;
                    };
                    job.apply(event);
                    if !job.is_running() {
                        self.job_finished(id);
                    }
                }
            }
        }
    }

    fn job_finished(&mut self, id: u64) {
        let Some(job) = self.tasks.jobs.iter().find(|job| job.id == id) else {
            return;
        };
        let failures = job.failures();
        let first_failure = job.steps.iter().position(|step| step.status.is_failure());
        let managers: Vec<String> = job.steps.iter().map(|step| step.manager.clone()).collect();
        self.notice = Some(match job.status {
            JobStatus::Succeeded => Notice::info(format!("{} {} finished", icons::OK, job.title)),
            JobStatus::Cancelled => Notice::error(format!("{} was stopped", job.title)),
            JobStatus::Failed if job.steps.len() == 1 => Notice {
                job: Some(id),
                ..Notice::error(format!("{} {} failed", icons::FAILED, job.title))
            },
            JobStatus::Failed => Notice {
                job: Some(id),
                ..Notice::error(format!(
                    "{} {}: {} of {} had problems",
                    icons::FAILED,
                    job.title,
                    failures,
                    plural(job.steps.len(), "source"),
                ))
            },
            JobStatus::Running => return,
        });
        if self.tasks.selected_job == Some(id) && first_failure.is_some() {
            self.tasks.selected_step = first_failure;
        }
        for manager in managers {
            self.load(OpKind::Installed, Some(&manager));
            self.load(OpKind::Updates, Some(&manager));
        }
        self.report_finished(id);
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        if self.applied_theme.as_ref() != Some(&self.draft.ui) {
            let complete = theme::apply(ctx, &self.draft.ui);
            self.palette = self.draft.ui.palette();
            if complete {
                self.applied_theme = Some(self.draft.ui.clone());
            } else {
                ctx.request_repaint();
            }
        }
    }

    fn shortcuts(&mut self, ui: &Ui) {
        let find = KeyboardShortcut::new(Modifiers::COMMAND, Key::F);
        let (find, refresh) =
            ui.input_mut(|input| (input.consume_shortcut(&find), input.key_pressed(Key::F5)));
        if find {
            self.view = View::Discover;
            self.browse.focus_search = true;
        }
        if refresh {
            self.actions.push(Action::CheckUpdates);
        }
    }

    pub(super) fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Starts `kind` queries for one manager, or for every active manager that supports it.
    pub(super) fn load(&mut self, kind: OpKind, only: Option<&str>) {
        let operation = match kind {
            OpKind::Installed => Operation::Installed,
            OpKind::Updates => Operation::Updates,
            _ => return,
        };
        for manager in self.engine.targets(kind) {
            let id = &manager.meta().id;
            if only.is_some_and(|only| only != id) {
                continue;
            }
            let generation = self.next_id();
            self.store.start(kind, id, generation);
            self.mailbox.query(
                Arc::clone(&self.engine),
                id.clone(),
                operation.clone(),
                generation,
            );
        }
    }

    pub(super) fn any_loading(&self, kind: OpKind) -> bool {
        self.engine
            .managers()
            .iter()
            .any(|m| self.store.is_loading(kind, &m.meta().id))
    }

    /// Ids and names of active managers that support `kind`, for filters.
    ///
    /// Search results come from preferred sources first, as `upgr install` would pick them.
    pub(super) fn sources(&self, kind: OpKind) -> Vec<(String, String)> {
        let mut targets = self.engine.targets(kind);
        if kind == OpKind::Search {
            let install = &self.engine.config().install;
            targets.sort_by_key(|m| install.rank(&m.meta().id));
        }
        targets
            .iter()
            .map(|m| (m.meta().id.clone(), m.meta().name.clone()))
            .collect()
    }

    pub(super) fn update_count(&self) -> usize {
        self.engine
            .targets(OpKind::Updates)
            .iter()
            .map(|m| self.store.packages(OpKind::Updates, &m.meta().id).len())
            .sum()
    }

    fn dispatch(&mut self, action: Action) {
        match action {
            Action::Navigate(view) => {
                self.view = view;
                self.browse.focus_search = view == View::Discover;
            }
            Action::Browse(id) => {
                self.view = View::Installed;
                self.browse.source = Some(id);
            }
            Action::CheckUpdates => {
                self.store.clear(OpKind::Updates);
                self.load(OpKind::Updates, None);
            }
            Action::Search => self.search(),
            Action::Request(request) => self.request(request),
            Action::Confirm => self.start_confirmed(),
            Action::Dismiss => self.confirm = None,
            Action::Cancel(id) => {
                self.tasks.confirm_stop = None;
                if let Some(job) = self.tasks.jobs.iter().find(|job| job.id == id) {
                    job.cancel.cancel();
                }
            }
            Action::ClearFinished => {
                self.tasks.jobs.retain(Job::is_running);
                self.tasks.selected_job = self.tasks.jobs.last().map(|job| job.id);
                self.tasks.selected_step = None;
            }
            Action::ShowJob(id, step) => {
                self.view = View::Activity;
                self.tasks.selected_job = Some(id);
                self.tasks.selected_step = step.or_else(|| {
                    let job = self.tasks.jobs.iter().find(|job| job.id == id)?;
                    job.steps.iter().position(|step| step.status.is_failure())
                });
            }
            Action::New(kind) => self.new_source(kind),
            Action::SuggestSteps => self.suggest_steps(),
            Action::Preview => self.preview(),
            Action::Save => self.save(),
            Action::Revert => {
                self.draft = self.config.clone();
                self.settings_page.error = None;
            }
            Action::Service(action) => self.service_action(action),
            Action::FinishSetup => {
                self.save();
                if self.settings_page.error.is_none() {
                    self.setup = None;
                    self.view = View::Overview;
                    self.notice = Some(Notice::info(
                        "You're all set. Everything you chose can be changed in Settings.",
                    ));
                }
            }
        }
    }

    fn search(&mut self) {
        let query = self.browse.query.trim().to_owned();
        self.store.clear(OpKind::Search);
        self.browse.searched.clone_from(&query);
        if query.is_empty() {
            return;
        }
        let operation = Operation::Search(query);
        if let Err(err) = operation.validate() {
            self.notice = Some(Notice::error(err.to_string()));
            return;
        }
        for manager in self.engine.targets(OpKind::Search) {
            let id = manager.meta().id.clone();
            let generation = self.next_id();
            self.store.start(OpKind::Search, &id, generation);
            self.mailbox
                .query(Arc::clone(&self.engine), id, operation.clone(), generation);
        }
    }

    fn request(&mut self, request: Request) {
        if self.tasks.jobs.iter().any(Job::is_running) {
            self.notice = Some(Notice::error("Wait for the running task to finish first"));
            return;
        }
        if self.service.lock.is_busy() {
            self.notice = Some(Notice::error(
                "An automatic task is running in the background; try again when it finishes",
            ));
            return;
        }
        let plans: crate::Result<Vec<Plan>> = request
            .items
            .into_iter()
            .map(|(id, operation)| self.engine.plan(&id, operation))
            .collect();
        match plans {
            Ok(plans) if plans.is_empty() => {
                self.notice = Some(Notice::info("Nothing to do"));
            }
            Ok(plans) => {
                let commands = plans
                    .iter()
                    .flat_map(|plan| self.engine.describe(plan))
                    .collect();
                self.confirm = Some(Confirm {
                    title: request.title,
                    verb: request.verb,
                    danger: request.danger,
                    plans,
                    commands,
                });
            }
            Err(err) => {
                self.notice = Some(Notice::error(err.to_string()));
            }
        }
    }

    fn start_confirmed(&mut self) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        let id = self.next_id();
        let steps = confirm
            .plans
            .iter()
            .filter_map(|plan| {
                let manager = self.engine.manager(&plan.manager).ok()?;
                Some(Step::new(manager.as_ref(), self.engine.describe(plan)))
            })
            .collect();
        let job = Job::new(id, confirm.title.clone(), steps);
        self.mailbox.run(
            Arc::clone(&self.engine),
            id,
            confirm.plans,
            job.cancel.clone(),
            self.service.lock.clone(),
        );
        self.notice = None;
        self.tasks.jobs.push(job);
        self.tasks.selected_job = Some(id);
        self.tasks.selected_step = None;
    }

    fn new_source(&mut self, kind: NewSource) {
        let draft = &mut self.draft;
        let added = match kind {
            NewSource::Commands | NewSource::Example => {
                let mut config = if kind == NewSource::Example {
                    CustomManagerConfig::example()
                } else {
                    CustomManagerConfig {
                        id: "custom".into(),
                        name: "My source".into(),
                        ..CustomManagerConfig::default()
                    }
                };
                config.id = unique_id(&config.id, |id| draft.custom.iter().any(|c| c.id == id));
                draft.custom.push(config);
                OwnSource::Custom(draft.custom.len() - 1)
            }
            NewSource::Repo => {
                let name = unique_id("my-program", |name| {
                    draft.git.iter().any(|repo| repo.name == name)
                });
                draft.git.push(GitRepoConfig {
                    name,
                    ..GitRepoConfig::default()
                });
                OwnSource::Repo(draft.git.len() - 1)
            }
            NewSource::Release => {
                let name = unique_id("my-program", |name| {
                    draft.release.iter().any(|release| release.name == name)
                });
                draft.release.push(ReleaseConfig {
                    name,
                    ..ReleaseConfig::default()
                });
                OwnSource::Release(draft.release.len() - 1)
            }
        };
        self.settings_page.selected = Some(added);
        self.settings_page.preview = None;
        self.settings_page.tab = SettingsTab::Custom;
        self.view = View::Settings;
    }

    fn suggest_steps(&mut self) {
        let Some(OwnSource::Repo(index)) = self.settings_page.selected else {
            return;
        };
        let Some(repo) = self.draft.git.get_mut(index) else {
            return;
        };
        let path = repo.path();
        let Some(suggestion) = git::suggest(&path) else {
            self.notice = Some(Notice::error(format!(
                "Couldn't tell how to build what's in {}",
                path.display()
            )));
            return;
        };
        suggestion.build.clone_into(&mut repo.build);
        suggestion.install.clone_into(&mut repo.install);
        repo.root = suggestion.root;
        self.notice = Some(Notice::info(format!(
            "Filled in the usual steps for a {} project; check them before saving",
            suggestion.kind
        )));
    }

    fn preview(&mut self) {
        let built: Result<Arc<dyn crate::manager::Manager>, String> =
            match OwnSource::settle(self.settings_page.selected, &self.draft) {
                Some(OwnSource::Custom(index)) => {
                    CustomManager::new(self.draft.custom[index].clone()).map(|m| Arc::new(m) as _)
                }
                Some(OwnSource::Repo(index)) => {
                    GitSource::new(vec![self.draft.git[index].clone()]).map(|m| Arc::new(m) as _)
                }
                Some(OwnSource::Release(index)) => {
                    ReleaseSource::probe(self.draft.release[index].clone())
                        .map(|m| Arc::new(m) as _)
                }
                None => return,
            };
        let manager = match built {
            Ok(manager) => manager,
            Err(err) => {
                self.notice = Some(Notice::error(err));
                return;
            }
        };
        let operation = match self.settings_page.preview_kind {
            OpKind::Search => Operation::Search(self.settings_page.preview_query.trim().to_owned()),
            OpKind::Updates => Operation::Updates,
            _ => Operation::Installed,
        };
        let generation = self.next_id();
        self.settings_page.preview = Some(Preview {
            generation,
            result: None,
        });
        self.mailbox
            .preview(Arc::clone(&self.engine), manager, operation, generation);
    }

    fn save(&mut self) {
        if let Err(err) = self.draft.save(&self.config_path) {
            self.settings_page.error = Some(err.to_string());
            return;
        }
        let sources_changed = self.draft.general != self.config.general
            || self.draft.managers != self.config.managers
            || self.draft.custom != self.config.custom
            || self.draft.git != self.config.git
            || self.draft.release != self.config.release;
        let background_changed = sources_changed
            || self.draft.background != self.config.background
            || self.draft.automations != self.config.automations;
        self.config = self.draft.clone();
        self.settings_page.error = None;
        self.notice = Some(Notice::info(format!(
            "Saved to {}",
            self.config_path.display()
        )));
        if sources_changed {
            match (self.factory)(self.config.clone()) {
                Ok(engine) => {
                    self.engine = Arc::new(engine);
                    self.store = Store::default();
                    self.browse.searched.clear();
                    self.load(OpKind::Installed, None);
                    self.load(OpKind::Updates, None);
                }
                Err(err) => self.settings_page.error = Some(err.to_string()),
            }
        }
        if background_changed {
            self.apply_background();
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}
