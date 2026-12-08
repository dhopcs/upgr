//! The command-line frontend.

mod args;
mod output;
mod packages;
mod prompt;

use std::io;
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, bail};
use serde::Serialize;
use tracing_subscriber::EnvFilter;

pub use args::{Cli, Command, ConfigAction, Selection, definition, parse};
use output::{Outcome, Spinner};
use packages::{Change, Mode};

use crate::config::{self, Config};
use crate::engine::{Engine, Frontend, Task};
use crate::human::{self, plural};
use crate::manager::{Category, Manager, OpKind, Operation, Package};
use crate::resolve;

/// Runs the CLI and converts the outcome into an exit code.
pub fn main(cli: Cli) -> ExitCode {
    init_logging(cli.verbose);
    match run(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            output::error(&format!("{err:#}"));
            ExitCode::FAILURE
        }
    }
}

fn init_logging(verbosity: u8) {
    let level = match verbosity {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .without_time()
        .try_init()
        .ok();
}

/// Executes a parsed command line; `Ok(false)` means "ran, but something failed".
pub fn run(cli: Cli) -> anyhow::Result<bool> {
    let path = cli.config.clone().unwrap_or_else(Config::default_path);
    let engine = || -> anyhow::Result<Engine> {
        let config = Config::load(&path)?;
        Ok(Engine::detect(config, Frontend::Terminal)?.assume_yes(cli.yes))
    };
    let Some(command) = cli.command else {
        return default_action(path);
    };
    match command {
        Command::Gui => gui(path),
        Command::Upgrade { select } => tasks(
            &engine()?,
            &select.managers,
            &Operation::Upgrade,
            cli.dry_run,
        ),
        Command::Refresh { select } => tasks(
            &engine()?,
            &select.managers,
            &Operation::Refresh,
            cli.dry_run,
        ),
        Command::Clean { select } => {
            tasks(&engine()?, &select.managers, &Operation::Clean, cli.dry_run)
        }
        Command::Install {
            packages,
            select,
            ask,
        } => packages::run(
            &engine()?,
            &packages,
            &select.managers,
            &Mode {
                change: Change::Install,
                ask,
                dry_run: cli.dry_run,
            },
        ),
        Command::Remove { packages, select } => packages::run(
            &engine()?,
            &packages,
            &select.managers,
            &Mode {
                change: Change::Remove,
                ask: false,
                dry_run: cli.dry_run,
            },
        ),
        Command::Updates { select, json } => {
            query(&engine()?, &select, Operation::Updates, None, json)
        }
        Command::Search {
            query: term,
            select,
            json,
        } => query(&engine()?, &select, Operation::Search(term), None, json),
        Command::List {
            filter,
            select,
            json,
        } => query(
            &engine()?,
            &select,
            Operation::Installed,
            filter.as_deref(),
            json,
        ),
        Command::Sources { json } => managers(&engine()?, json),
        Command::Daemon => daemon(path),
        Command::Automations { json } => automations(&Config::load(&path)?, json),
        Command::Config { action } => config_command(action, &path),
        Command::Completions { shell } => {
            clap_complete::generate(shell, &mut definition(), "upgr", &mut io::stdout());
            Ok(true)
        }
        #[cfg(target_os = "macos")]
        Command::Askpass => askpass(),
        #[cfg(unix)]
        Command::Elevate { socket } => {
            crate::exec::serve(&socket)?;
            Ok(true)
        }
    }
}

/// When a task started upgr under the name of its escalation program, such
/// as `pkexec`, runs the command given as root through that task and returns
/// how it went. `None` when upgr was started as itself.
pub fn stand_in() -> Option<ExitCode> {
    #[cfg(unix)]
    {
        crate::exec::stand_in()
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Shows a password dialog and prints what was typed. Exits with failure
/// when cancelled, which sudo takes as a refusal.
#[cfg(target_os = "macos")]
fn askpass() -> anyhow::Result<bool> {
    let script = r#"text returned of (display dialog "upgr needs your password to make changes to the system." default answer "" with hidden answer with title "upgr" with icon caution)"#;
    let output = process::Command::new("osascript")
        .args(["-e", script])
        .stdin(process::Stdio::null())
        .output()
        .context("could not show a password dialog")?;
    if !output.status.success() {
        return Ok(false);
    }
    io::Write::write_all(&mut io::stdout(), &output.stdout)?;
    Ok(true)
}

/// Opens the GUI when a display is available, and prints help otherwise.
fn default_action(path: PathBuf) -> anyhow::Result<bool> {
    let set = |var: &str| std::env::var_os(var).is_some_and(|value| !value.is_empty());
    // Windows and macOS always have one, except over SSH.
    let has_display = if cfg!(any(windows, target_os = "macos")) {
        !set("SSH_CONNECTION") && !set("SSH_TTY")
    } else {
        set("DISPLAY") || set("WAYLAND_DISPLAY")
    };
    if cfg!(feature = "gui") && has_display {
        return gui(path);
    }
    definition().print_help()?;
    Ok(true)
}

#[cfg(feature = "gui")]
fn gui(path: PathBuf) -> anyhow::Result<bool> {
    let config = Config::load(&path)?;
    crate::gui::run(config, path)?;
    Ok(true)
}

#[cfg(not(feature = "gui"))]
fn gui(_path: PathBuf) -> anyhow::Result<bool> {
    bail!("this build of upgr has no graphical interface; rebuild with `--features gui`")
}

#[cfg(feature = "background")]
fn daemon(path: PathBuf) -> anyhow::Result<bool> {
    crate::service::run(path)?;
    Ok(true)
}

#[cfg(not(feature = "background"))]
fn daemon(_path: PathBuf) -> anyhow::Result<bool> {
    bail!("this build of upgr has no background service; rebuild with `--features background`")
}

#[derive(Serialize)]
struct AutomationReport<'a> {
    id: &'a str,
    name: String,
    enabled: bool,
    description: String,
    last_run: Option<jiff::Timestamp>,
    next_run: Option<jiff::Timestamp>,
}

fn automations(config: &Config, json: bool) -> anyhow::Result<bool> {
    let paths = crate::service::Paths::detect();
    let state = crate::automation::State::load(&paths.state_file());
    let running = crate::service::is_running(&paths);
    let now = jiff::ZonedDateTime::now();
    let reports: Vec<AutomationReport<'_>> = config
        .automations
        .iter()
        .map(|rule| {
            let memory = state.rules.get(&rule.id);
            let last_run = memory.and_then(|m| m.last_run);
            let armed = memory.map_or(now.timestamp(), |m| m.armed);
            AutomationReport {
                id: &rule.id,
                name: rule.title(),
                enabled: rule.enabled,
                description: rule.describe(&|id| id.to_owned()),
                last_run,
                next_run: rule
                    .enabled
                    .then(|| rule.when.next_run(last_run, armed, &now))
                    .flatten(),
            }
        })
        .collect();
    if json {
        print_json(&reports)?;
        return Ok(true);
    }
    output::automations(&reports_view(&reports), running, config.background.enabled);
    Ok(true)
}

fn reports_view(reports: &[AutomationReport<'_>]) -> Vec<output::AutomationRow> {
    let now = jiff::Timestamp::now();
    reports
        .iter()
        .map(|report| output::AutomationRow {
            id: report.id.to_owned(),
            name: report.name.clone(),
            enabled: report.enabled,
            description: report.description.clone(),
            when: match (report.next_run, report.last_run) {
                (Some(next), _) => human::until(next.duration_since(now)),
                (None, Some(last)) => format!("ran {}", human::ago(now.duration_since(last))),
                (None, None) => String::new(),
            },
        })
        .collect()
}

/// Runs a mutating operation on each selected manager in turn, then summarises.
fn tasks(
    engine: &Engine,
    ids: &[String],
    operation: &Operation,
    dry_run: bool,
) -> anyhow::Result<bool> {
    operation.validate()?;
    let managers = engine.select(ids, operation.kind())?;
    if managers.is_empty() {
        output::warn(&format!(
            "no enabled source can {}; see `upgr sources`",
            operation.kind()
        ));
        return Ok(true);
    }
    if managers.len() > 1 {
        let names: Vec<&str> = managers.iter().map(|m| m.meta().name.as_str()).collect();
        output::step(&format!(
            "{} {}: {}",
            capitalized(operation.kind().as_str()),
            plural(managers.len(), "source"),
            names.join(", ")
        ));
    }
    let plans = managers
        .into_iter()
        .map(|manager| (manager, operation.clone()))
        .collect();
    Ok(run_each(engine, plans, dry_run))
}

/// Runs each manager's operation in turn, then summarises when there were several.
///
/// They run as one task, so the password is asked for at most once.
fn run_each(engine: &Engine, plans: Vec<(Arc<dyn Manager>, Operation)>, dry_run: bool) -> bool {
    let task = engine.task();
    let mut outcomes = Vec::new();
    for (manager, operation) in &plans {
        output::section(manager.as_ref());
        let outcome = run_plan(engine, &task, manager.as_ref(), operation, dry_run);
        if let Outcome::Failed(reason, _) = &outcome {
            output::error(reason);
        }
        outcomes.push((manager.meta().name.clone(), outcome));
    }
    if outcomes.len() > 1 {
        output::summary(&outcomes);
    }
    !outcomes
        .iter()
        .any(|(_, outcome)| matches!(outcome, Outcome::Failed(..)))
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn run_plan(
    engine: &Engine,
    task: &Task,
    manager: &dyn Manager,
    operation: &Operation,
    dry_run: bool,
) -> Outcome {
    let plan = match engine.plan(&manager.meta().id, operation.clone()) {
        Ok(plan) => plan,
        Err(err) => return Outcome::failed(&err),
    };
    for line in engine.describe(&plan) {
        output::command(&line);
    }
    if dry_run {
        return Outcome::Skipped;
    }
    let started = Instant::now();
    match task.run_interactive(&plan) {
        Ok(()) => Outcome::Done(started.elapsed()),
        Err(err) => Outcome::failed(&err),
    }
}

#[derive(Serialize)]
struct QueryReport<'a> {
    packages: Vec<&'a Package>,
    errors: Vec<QueryError>,
}

#[derive(Serialize)]
struct QueryError {
    manager: String,
    error: String,
}

/// Runs a query on every selected manager in parallel and prints the results.
///
/// Fails only when every manager failed, so one broken source does not hide the rest.
fn query(
    engine: &Engine,
    select: &Selection,
    operation: Operation,
    filter: Option<&str>,
    json: bool,
) -> anyhow::Result<bool> {
    operation.validate()?;
    let kind = operation.kind();
    let mut managers = engine.select(&select.managers, kind)?;
    if managers.is_empty() {
        output::warn(&format!("no enabled source supports `{kind}`"));
        return Ok(true);
    }
    if kind == OpKind::Search {
        let install = &engine.config().install;
        managers.sort_by_key(|m| install.rank(&m.meta().id));
    }
    let mut results = {
        let waiting = Arc::new(Mutex::new(
            managers
                .iter()
                .map(|m| m.meta().name.clone())
                .collect::<Vec<_>>(),
        ));
        let verb = match kind {
            OpKind::Search => "Searching",
            OpKind::Updates => "Checking for updates in",
            _ => "Listing",
        };
        let _spinner = (!json).then(|| {
            let waiting = Arc::clone(&waiting);
            Spinner::start(move || {
                let names = waiting
                    .lock()
                    .expect("never held across a panic")
                    .join(", ");
                format!("{verb} {names}")
            })
        });
        engine.query_many_with(&managers, &operation, &|manager| {
            let mut waiting = waiting.lock().expect("never held across a panic");
            waiting.retain(|name| *name != manager.meta().name);
        })
    };
    if let Some(filter) = filter.map(str::to_lowercase) {
        for (_, result) in &mut results {
            if let Ok(list) = result {
                list.retain(|p| p.name.to_lowercase().contains(&filter));
            }
        }
    }
    if let Operation::Search(term) = &operation {
        for (_, result) in &mut results {
            if let Ok(list) = result {
                resolve::sort_by_relevance(term, list);
            }
        }
    }
    let failures = results.iter().filter(|(_, r)| r.is_err()).count();
    if json {
        print_json(&QueryReport {
            packages: results
                .iter()
                .filter_map(|(_, r)| r.as_ref().ok())
                .flatten()
                .collect(),
            errors: results
                .iter()
                .filter_map(|(m, r)| {
                    r.as_ref().err().map(|err| QueryError {
                        manager: m.meta().id.clone(),
                        error: err.to_string(),
                    })
                })
                .collect(),
        })?;
    } else {
        let shown = output::packages(kind, &results);
        output::total(kind, shown, results.len() - failures);
        match kind {
            OpKind::Search if shown > 0 => {
                output::hint(
                    "Install with `upgr i <name>`, or `upgr i <source>:<name>` to pick the source.",
                );
            }
            OpKind::Updates if shown > 0 => output::hint("Install them with `upgr up`."),
            _ => {}
        }
    }
    Ok(failures < results.len())
}

#[derive(Serialize)]
struct ManagerReport<'a> {
    id: &'a str,
    name: &'a str,
    description: &'a str,
    category: Category,
    available: bool,
    enabled: bool,
    upgrade: bool,
    capabilities: Vec<OpKind>,
}

fn managers(engine: &Engine, json: bool) -> anyhow::Result<bool> {
    if !json {
        output::managers(engine);
        return Ok(true);
    }
    let reports: Vec<_> = engine
        .managers()
        .iter()
        .map(|manager: &Arc<dyn Manager>| {
            let meta = manager.meta();
            let settings = engine.config().settings(&meta.id);
            ManagerReport {
                id: &meta.id,
                name: &meta.name,
                description: &meta.description,
                category: meta.category,
                available: manager.is_available(),
                enabled: settings.enabled,
                upgrade: settings.upgrade,
                capabilities: manager.capabilities(),
            }
        })
        .collect();
    print_json(&reports)?;
    Ok(true)
}

fn print_json(value: &impl Serialize) -> anyhow::Result<()> {
    anstream::println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

/// Runs `editor` on `path`. The editor may carry arguments, as in
/// `code --wait`; on Unix it is a shell command, as other programs treat it.
fn editor_command(editor: &str, path: &Path) -> process::Command {
    if cfg!(windows) {
        // A program path may have spaces in it; otherwise the words after
        // the first are arguments.
        let (program, args) = if crate::exec::which(editor).is_some() {
            (editor, "")
        } else {
            editor.split_once(' ').unwrap_or((editor, ""))
        };
        let mut command = process::Command::new(program);
        command.args(args.split_whitespace()).arg(path);
        command
    } else {
        let mut command = process::Command::new("sh");
        command
            .args(["-c", &format!("{editor} \"$1\""), "sh"])
            .arg(path);
        command
    }
}

fn config_command(action: ConfigAction, path: &Path) -> anyhow::Result<bool> {
    match action {
        ConfigAction::Path => anstream::println!("{}", path.display()),
        ConfigAction::Init { force } => {
            if path.exists() && !force {
                bail!(
                    "{} already exists; pass --force to overwrite it",
                    path.display()
                );
            }
            config::write_atomic(path, config::TEMPLATE.as_bytes())?;
            anstream::println!("Wrote {}", path.display());
        }
        ConfigAction::Show => {
            let config = Config::load(path)?;
            anstream::print!("{}", toml::to_string_pretty(&config)?);
        }
        ConfigAction::Check => {
            let config = Config::load(path)?;
            let engine = Engine::detect(config, Frontend::Terminal)?;
            for id in &engine.config().install.prefer {
                if engine.manager(id).is_err() {
                    output::warn(&format!(
                        "`[install] prefer` lists `{id}`, which isn't a known source"
                    ));
                }
            }
            anstream::println!("{} is valid", path.display());
        }
        ConfigAction::Edit => {
            if !path.exists() {
                config::write_atomic(path, config::TEMPLATE.as_bytes())?;
            }
            let editor = ["VISUAL", "EDITOR"]
                .iter()
                .find_map(|var| std::env::var(var).ok().filter(|v| !v.trim().is_empty()))
                .unwrap_or_else(|| if cfg!(windows) { "notepad" } else { "vi" }.to_owned());
            let status = editor_command(&editor, path)
                .status()
                .with_context(|| format!("could not start editor `{editor}`"))?;
            if !status.success() {
                bail!("editor `{editor}` exited with {status}");
            }
            Config::load(path)?;
            anstream::println!("{} is valid", path.display());
        }
    }
    Ok(true)
}
