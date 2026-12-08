//! High-level operations shared by the CLI and GUI.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::{panic, thread};

use crate::config::Config;
use crate::diagnose::{Diagnosis, explain};
use crate::exec::{CancelToken, Line, Runner};
use crate::manager::{CommandSpec, Manager, OpKind, Operation, Options, Package, Registry};
use crate::{Error, Result};

/// Which kind of frontend is driving the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frontend {
    /// Commands run attached to a terminal and may prompt.
    Terminal,
    /// Commands run without a terminal, so prompts are answered automatically.
    Graphical,
}

/// The commands that will carry out one operation on one manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Manager id.
    pub manager: String,
    /// What the commands accomplish.
    pub operation: Operation,
    /// The commands, run in order.
    pub commands: Vec<CommandSpec>,
}

/// One manager's answer to a query.
pub type QueryResult = (Arc<dyn Manager>, Result<Vec<Package>>);

/// Output lines kept to explain a failed run.
const TAIL: usize = 80;

/// A run that failed or was stopped, with the end of its output.
#[derive(Debug)]
pub struct RunFailure {
    /// What went wrong; [`Error::Cancelled`] when it was stopped.
    pub error: Error,
    /// The last lines of output, oldest first.
    pub tail: Vec<String>,
}

impl RunFailure {
    /// What the failure means, in plain language.
    pub fn diagnosis(&self) -> Diagnosis {
        let tail: Vec<&str> = self.tail.iter().map(String::as_str).collect();
        explain(&self.error, &tail)
    }
}

/// Configuration, managers and a runner, combined.
pub struct Engine {
    config: Config,
    registry: Registry,
    runner: Runner,
    options: Options,
}

impl Engine {
    /// Assembles an engine from explicit parts.
    pub fn new(config: Config, registry: Registry, frontend: Frontend) -> Self {
        let graphical = frontend == Frontend::Graphical;
        let escalator = config.general.escalation.escalator(graphical);
        let options = Options {
            assume_yes: graphical || config.general.assume_yes,
            escalator: escalator.as_ref().map(|e| e.program.clone()),
        };
        Self {
            config,
            registry,
            runner: Runner::new(escalator),
            options,
        }
    }

    /// Detects built-in managers and builds an engine for `config`.
    pub fn detect(config: Config, frontend: Frontend) -> Result<Self> {
        let registry = Registry::detect(&config.custom)
            .and_then(|registry| registry.with_git(&config.git))
            .and_then(|registry| registry.with_releases(&config.release))
            .map_err(Error::InvalidSource)?;
        Ok(Self::new(config, registry, frontend))
    }

    /// Additionally answers yes to every prompt when `yes` is set.
    #[must_use]
    pub fn assume_yes(mut self, yes: bool) -> Self {
        self.options.assume_yes |= yes;
        self
    }

    /// Whether prompts are answered with yes, by the config or `--yes`.
    pub fn answers_yes(&self) -> bool {
        self.options.assume_yes
    }

    /// The configuration in use.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The runner in use.
    pub fn runner(&self) -> &Runner {
        &self.runner
    }

    /// Every registered manager.
    pub fn managers(&self) -> &[Arc<dyn Manager>] {
        self.registry.all()
    }

    /// The manager with the given id.
    pub fn manager(&self, id: &str) -> Result<&Arc<dyn Manager>> {
        self.registry
            .get(id)
            .ok_or_else(|| Error::UnknownManager(id.to_owned()))
    }

    /// Whether a manager is installed and enabled in the config.
    pub fn is_active(&self, manager: &dyn Manager) -> bool {
        manager.is_available() && self.config.settings(&manager.meta().id).enabled
    }

    /// Active managers that support `kind`; for upgrades, only those included in "upgrade everything".
    pub fn targets(&self, kind: OpKind) -> Vec<Arc<dyn Manager>> {
        self.active()
            .filter(|m| m.supports(kind))
            .filter(|m| kind != OpKind::Upgrade || self.config.settings(&m.meta().id).upgrade)
            .cloned()
            .collect()
    }

    /// The managers named by `ids`, or [`Self::targets`] when `ids` is empty.
    ///
    /// Explicitly named managers are used even if disabled in the config, but
    /// must be installed and support `kind`.
    pub fn select(&self, ids: &[String], kind: OpKind) -> Result<Vec<Arc<dyn Manager>>> {
        if ids.is_empty() {
            return Ok(self.targets(kind));
        }
        ids.iter()
            .map(|id| {
                let manager = self.manager(id)?;
                if !manager.is_available() {
                    return Err(Error::Unavailable(manager.meta().name.clone()));
                }
                if !manager.supports(kind) {
                    return Err(Error::Unsupported {
                        manager: manager.meta().name.clone(),
                        op: kind,
                    });
                }
                Ok(Arc::clone(manager))
            })
            .collect()
    }

    /// Validates `operation` and works out the commands for it.
    pub fn plan(&self, id: &str, operation: Operation) -> Result<Plan> {
        operation.validate()?;
        let manager = self.manager(id)?;
        let commands =
            manager
                .commands(&operation, &self.options)
                .ok_or_else(|| Error::Unsupported {
                    manager: manager.meta().name.clone(),
                    op: operation.kind(),
                })?;
        Ok(Plan {
            manager: id.to_owned(),
            operation,
            commands,
        })
    }

    /// The plan's commands as they will be run, escalation included.
    pub fn describe(&self, plan: &Plan) -> Vec<String> {
        plan.commands
            .iter()
            .map(|spec| self.runner.describe(spec))
            .collect()
    }

    /// Runs a query and parses its output.
    pub fn query(&self, id: &str, operation: Operation) -> Result<Vec<Package>> {
        self.query_with(self.manager(id)?.as_ref(), operation)
    }

    /// Runs a query with any manager, registered or not, such as a custom source being edited.
    pub fn query_with(&self, manager: &dyn Manager, operation: Operation) -> Result<Vec<Package>> {
        operation.validate()?;
        let kind = operation.kind();
        let commands =
            manager
                .commands(&operation, &self.options)
                .ok_or_else(|| Error::Unsupported {
                    manager: manager.meta().name.clone(),
                    op: kind,
                })?;
        let stdout = commands
            .iter()
            .map(|spec| self.runner.capture(spec))
            .collect::<Result<String>>()?;
        let mut seen = HashSet::new();
        let mut packages = manager.parse(kind, &stdout);
        packages
            .retain(|p| seen.insert((p.name.clone(), p.version.clone(), p.new_version.clone())));
        for package in &mut packages {
            package.manager.clone_from(&manager.meta().id);
        }
        Ok(packages)
    }

    /// Runs the same query on several managers in parallel, keeping their order.
    pub fn query_many(
        &self,
        managers: &[Arc<dyn Manager>],
        operation: &Operation,
    ) -> Vec<QueryResult> {
        self.query_many_with(managers, operation, &|_| {})
    }

    /// Like [`Self::query_many`], calling `on_done` as each manager answers.
    pub fn query_many_with(
        &self,
        managers: &[Arc<dyn Manager>],
        operation: &Operation,
        on_done: &(dyn Fn(&dyn Manager) + Sync),
    ) -> Vec<QueryResult> {
        thread::scope(|scope| {
            let handles: Vec<_> = managers
                .iter()
                .map(|manager| {
                    scope.spawn(move || {
                        let result = self.query_with(manager.as_ref(), operation.clone());
                        on_done(manager.as_ref());
                        result
                    })
                })
                .collect();
            managers
                .iter()
                .cloned()
                .zip(handles)
                .map(|(manager, handle)| {
                    let result = handle.join().unwrap_or_else(|p| panic::resume_unwind(p));
                    (manager, result)
                })
                .collect()
        })
    }

    /// Starts a task: plans run one after another as one thing the user
    /// asked for, such as "upgrade everything". The password is asked for by
    /// the first command that needs root, and not again until the task is
    /// dropped.
    pub fn task(&self) -> Task {
        Task {
            runner: self.runner.for_task(),
        }
    }

    /// Active managers, in display order.
    pub fn active(&self) -> impl Iterator<Item = &Arc<dyn Manager>> {
        self.managers()
            .iter()
            .filter(|m| self.is_active(m.as_ref()))
    }
}

/// Plans run as one; see [`Engine::task`].
pub struct Task {
    runner: Runner,
}

impl Task {
    /// Runs a plan attached to the terminal.
    pub fn run_interactive(&self, plan: &Plan) -> Result<()> {
        plan.commands
            .iter()
            .try_for_each(|spec| self.runner.run_interactive(spec))
    }

    /// Runs a plan without a terminal, streaming output lines to `on_line`.
    pub fn run_streaming(
        &self,
        plan: &Plan,
        cancel: &CancelToken,
        on_line: &mut dyn FnMut(Line),
    ) -> Result<()> {
        plan.commands
            .iter()
            .try_for_each(|spec| self.runner.run_streaming(spec, cancel, on_line))
    }

    /// [`Self::run_streaming`], keeping the end of the output to explain a failure.
    pub fn run_watched(
        &self,
        plan: &Plan,
        cancel: &CancelToken,
        on_line: &mut dyn FnMut(Line),
    ) -> Result<(), RunFailure> {
        let mut tail = VecDeque::with_capacity(TAIL);
        let result = self.run_streaming(plan, cancel, &mut |line| {
            if tail.len() == TAIL {
                tail.pop_front();
            }
            tail.push_back(line.text.clone());
            on_line(line);
        });
        result.map_err(|error| RunFailure {
            error,
            tail: tail.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::config::ManagerSettings;
    use crate::exec::Escalation;
    use crate::manager::custom::CustomManagerConfig;
    use crate::manager::testing::failing_script;

    fn fake(id: &str, commands: &[(OpKind, &str)]) -> CustomManagerConfig {
        CustomManagerConfig {
            id: id.into(),
            name: id.to_uppercase(),
            root: true,
            commands: commands
                .iter()
                .map(|(k, v)| (*k, (*v).to_owned()))
                .collect(),
            ..CustomManagerConfig::default()
        }
    }

    fn engine(custom: Vec<CustomManagerConfig>, managers: &[(&str, ManagerSettings)]) -> Engine {
        let mut config = Config {
            custom,
            ..Config::default()
        };
        config.general.escalation = Escalation::Sudo;
        config.managers = managers
            .iter()
            .map(|(id, settings)| ((*id).to_owned(), *settings))
            .collect::<BTreeMap<_, _>>();
        let registry = Registry::new(Vec::new(), &config.custom).unwrap();
        Engine::new(config, registry, Frontend::Terminal)
    }

    #[test]
    fn queries_parse_and_tag_packages() {
        let engine = engine(
            vec![fake(
                "a",
                &[(
                    OpKind::Updates,
                    "echo 'x 1 -> 2'; echo 'y 3 4'; echo 'y 3 4'",
                )],
            )],
            &[],
        );
        let packages = engine.query("a", Operation::Updates).unwrap();
        assert_eq!(packages.len(), 2);
        assert!(packages.iter().all(|p| p.manager == "a"));
        assert_eq!(packages[1].new_version.as_deref(), Some("4"));
    }

    #[test]
    fn targets_respect_settings() {
        let off = ManagerSettings {
            enabled: false,
            upgrade: true,
        };
        let no_upgrade = ManagerSettings {
            enabled: true,
            upgrade: false,
        };
        let engine = engine(
            vec![
                fake("a", &[(OpKind::Upgrade, "true")]),
                fake("b", &[(OpKind::Upgrade, "true"), (OpKind::Clean, "true")]),
                fake("c", &[(OpKind::Upgrade, "true")]),
            ],
            &[("a", off), ("b", no_upgrade)],
        );
        let ids = |list: Vec<Arc<dyn Manager>>| {
            list.iter().map(|m| m.meta().id.clone()).collect::<Vec<_>>()
        };
        assert_eq!(ids(engine.targets(OpKind::Upgrade)), ["c"]);
        assert_eq!(ids(engine.targets(OpKind::Clean)), ["b"]);
        assert_eq!(
            ids(engine.select(&["a".into()], OpKind::Upgrade).unwrap()),
            ["a"]
        );
        assert!(matches!(
            engine.select(&["nope".into()], OpKind::Upgrade),
            Err(Error::UnknownManager(_))
        ));
        assert!(matches!(
            engine.select(&["a".into()], OpKind::Search),
            Err(Error::Unsupported { .. })
        ));
    }

    #[test]
    fn plans_describe_escalation() {
        let engine = engine(
            vec![fake("a", &[(OpKind::Install, "tool add {packages}")])],
            &[],
        );
        let plan = engine
            .plan("a", Operation::Install(vec!["pkg".into()]))
            .unwrap();
        let script = CommandSpec::native_shell("tool add pkg");
        assert_eq!(engine.describe(&plan), [format!("sudo {script}")]);
        assert!(matches!(
            engine.plan("a", Operation::Install(vec!["--evil".into()])),
            Err(Error::InvalidPackage(_))
        ));
        assert!(matches!(
            engine.plan("a", Operation::Clean),
            Err(Error::Unsupported { .. })
        ));
    }

    #[test]
    fn query_many_keeps_order_and_errors() {
        let engine = engine(
            vec![
                fake("slow", &[(OpKind::Installed, "sleep 0.2; echo 's 1'")]),
                fake("bad", &[(OpKind::Installed, &failing_script("oops"))]),
                fake("fast", &[(OpKind::Installed, "echo 'f 1'")]),
            ],
            &[],
        );
        let targets = engine.targets(OpKind::Installed);
        let results = engine.query_many(&targets, &Operation::Installed);
        let ids: Vec<_> = results.iter().map(|(m, _)| m.meta().id.as_str()).collect();
        assert_eq!(ids, ["slow", "bad", "fast"]);
        assert!(results[1].1.is_err());
        assert_eq!(results[2].1.as_ref().map(Vec::len).ok(), Some(1));
    }

    #[test]
    fn streams_task_output() {
        let mut config = Config {
            custom: vec![fake("a", &[(OpKind::Upgrade, "echo one; echo two")])],
            ..Config::default()
        };
        config.custom[0].root = false;
        let registry = Registry::new(Vec::new(), &config.custom).unwrap();
        let engine = Engine::new(config, registry, Frontend::Graphical);
        let plan = engine.plan("a", Operation::Upgrade).unwrap();
        let mut lines = Vec::new();
        engine
            .task()
            .run_streaming(&plan, &CancelToken::default(), &mut |line| {
                lines.push(line.text);
            })
            .unwrap();
        assert_eq!(lines, ["one", "two"]);
    }
}
