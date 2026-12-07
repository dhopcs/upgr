//! Terminal output: colors degrade automatically when piped or when `NO_COLOR` is set.

use std::io::{self, IsTerminal, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anstream::{eprint, eprintln, println};
use anstyle::{AnsiColor, Style};

use crate::diagnose::{Diagnosis, explain};
use crate::engine::{Engine, QueryResult};
use crate::human::plural;
use crate::manager::{Manager, OpKind, Package};

pub(crate) const BOLD: Style = Style::new().bold();
pub(crate) const DIM: Style = Style::new().dimmed();
pub(crate) const ACCENT: Style = AnsiColor::Cyan.on_default().bold();
pub(crate) const GOOD: Style = AnsiColor::Green.on_default();
pub(crate) const WARN: Style = AnsiColor::Yellow.on_default().bold();
pub(crate) const BAD: Style = AnsiColor::Red.on_default().bold();

/// How one manager's task ended.
pub(crate) enum Outcome {
    /// Finished successfully.
    Done(Duration),
    /// Failed with a message and its plain-language explanation.
    Failed(String, Diagnosis),
    /// Not run because of `--dry-run`.
    Skipped,
}

impl Outcome {
    pub(crate) fn failed(error: &crate::Error) -> Self {
        let message = match error {
            crate::Error::Failed { reason, .. } => format!("{reason}; see its output above"),
            other => other.to_string(),
        };
        Self::Failed(message, explain(error, &[]))
    }
}

pub(crate) fn warn(message: &str) {
    eprintln!("{WARN}warning:{WARN:#} {message}");
}

pub(crate) fn error(message: &str) {
    eprintln!("{BAD}error:{BAD:#} {message}");
}

/// Prints a dimmed suggestion of what to do next.
pub(crate) fn hint(message: &str) {
    println!("{DIM}{message}{DIM:#}");
}

/// Prints a step of upgr's own work, such as which source was picked.
pub(crate) fn step(message: &str) {
    println!("{ACCENT}::{ACCENT:#} {message}");
}

/// Prints a heading for one manager's work.
pub(crate) fn section(manager: &dyn Manager) {
    let meta = manager.meta();
    println!("\n{ACCENT}==>{ACCENT:#} {BOLD}{}{BOLD:#}", meta.name);
}

/// Prints a command line about to run.
pub(crate) fn command(line: &str) {
    println!("  {DIM}${DIM:#} {line}");
}

/// Prints the result of every manager after a multi-manager task.
pub(crate) fn summary(outcomes: &[(String, Outcome)]) {
    let width = outcomes
        .iter()
        .map(|(name, _)| name.chars().count())
        .max()
        .unwrap_or(0);
    println!("\n{BOLD}Summary{BOLD:#}");
    for (name, outcome) in outcomes {
        let name = format!("{name:width$}");
        match outcome {
            Outcome::Done(elapsed) => {
                println!(
                    "  {GOOD}✔{GOOD:#} {name}  {DIM}{:.1}s{DIM:#}",
                    elapsed.as_secs_f32()
                );
            }
            Outcome::Failed(reason, diagnosis) => {
                if diagnosis.recognised {
                    let items = if diagnosis.items.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", diagnosis.items.join(", "))
                    };
                    println!("  {BAD}✘{BAD:#} {name}  {}{items}", diagnosis.summary);
                    println!("    {:width$}  {DIM}{}{DIM:#}", "", diagnosis.advice);
                } else {
                    println!("  {BAD}✘{BAD:#} {name}  {reason}");
                }
            }
            Outcome::Skipped => println!("  {DIM}–{DIM:#} {name}  {DIM}dry run{DIM:#}"),
        }
    }
}

/// The width of the terminal stdout is attached to, or `None` when piped.
pub(crate) fn width() -> Option<usize> {
    terminal_size::terminal_size_of(io::stdout()).map(|(w, _)| usize::from(w.0))
}

/// Shortens `text` to `max` characters, ending with "..." when cut.
pub(crate) fn fit(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(3)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push_str("...");
    cut
}

/// `text` padded with spaces to `width` characters.
pub(crate) fn pad(text: &str, width: usize) -> String {
    format!("{text:width$}")
}

/// Prints query results grouped by manager, and returns how many packages were shown.
///
/// Sources with nothing to show are gathered on one line at the end instead of
/// each taking up space.
pub(crate) fn packages(kind: OpKind, results: &[QueryResult]) -> usize {
    let mut shown = 0;
    let mut empty = Vec::new();
    for (manager, result) in results {
        let name = &manager.meta().name;
        match result {
            Err(err) => {
                let diagnosis = explain(err, &[]);
                println!("{ACCENT}{name}{ACCENT:#}");
                println!("  {WARN}!{WARN:#} {}", diagnosis.headline());
                if diagnosis.recognised {
                    println!("    {DIM}{}{DIM:#}", diagnosis.advice);
                }
            }
            Ok(list) if list.is_empty() => empty.push(name.as_str()),
            Ok(list) => {
                println!("{ACCENT}{name}{ACCENT:#} {DIM}{}{DIM:#}", list.len());
                print_rows(kind, list);
                shown += list.len();
            }
        }
    }
    if !empty.is_empty() {
        let label = match kind {
            OpKind::Updates => "Up to date",
            OpKind::Search => "No matches",
            _ => "Nothing installed",
        };
        println!("{DIM}{label}: {}{DIM:#}", empty.join(", "));
    }
    shown
}

fn print_rows(kind: OpKind, list: &[Package]) {
    let name_width = list
        .iter()
        .map(|p| p.name.chars().count())
        .max()
        .unwrap_or(0);
    let version_width = list
        .iter()
        .map(|p| p.version.as_deref().map_or(0, |v| v.chars().count()))
        .max()
        .unwrap_or(0);
    let columns = width();
    for package in list {
        let name = pad(&package.name, name_width);
        let version = pad(package.version.as_deref().unwrap_or(""), version_width);
        match kind {
            OpKind::Updates => {
                let new = package.new_version.as_deref().unwrap_or("?");
                println!("  {BOLD}{name}{BOLD:#}  {DIM}{version}{DIM:#} → {GOOD}{new}{GOOD:#}");
            }
            OpKind::Search => {
                let mark = if package.installed { "installed " } else { "" };
                let used = 2 + name_width + 2 + version_width + 2 + mark.len();
                let description = package.description.as_deref().unwrap_or("");
                let description = match columns {
                    Some(columns) => fit(description, columns.saturating_sub(used).max(20)),
                    None => description.to_owned(),
                };
                println!(
                    "  {BOLD}{name}{BOLD:#}  {version}  {GOOD}{mark}{GOOD:#}{DIM}{description}{DIM:#}"
                );
            }
            _ => println!("  {name}  {DIM}{version}{DIM:#}"),
        }
    }
}

/// Prints a closing line for a query.
pub(crate) fn total(kind: OpKind, count: usize, sources: usize) {
    let noun = match kind {
        OpKind::Updates => "update",
        OpKind::Search => "result",
        _ => "package",
    };
    println!(
        "\n{BOLD}{}{BOLD:#} from {}",
        plural(count, noun),
        plural(sources, "source")
    );
}

/// An animated status line on stderr, shown only when stderr is a terminal.
///
/// The line is cleared when the spinner is dropped.
pub(crate) struct Spinner {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Spinner {
    /// Starts drawing `status()` beside a spinner until dropped.
    pub(crate) fn start(status: impl Fn() -> String + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stderr = io::stderr();
        if !stderr.is_terminal() {
            return Self { stop, thread: None };
        }
        let columns =
            terminal_size::terminal_size_of(&stderr).map_or(80, |(w, _)| usize::from(w.0));
        let flag = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
            let mut drawn: usize = 0;
            for frame in FRAMES.iter().cycle() {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                let text = fit(&status(), columns.saturating_sub(3));
                let len = text.chars().count() + 2;
                eprint!(
                    "\r{ACCENT}{frame}{ACCENT:#} {DIM}{text}{DIM:#}{}",
                    " ".repeat(drawn.saturating_sub(len))
                );
                let _ = io::stderr().flush();
                drawn = len;
                thread::park_timeout(Duration::from_millis(80));
            }
            eprint!("\r{}\r", " ".repeat(drawn));
            let _ = io::stderr().flush();
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

/// Prints the source overview table.
pub(crate) fn managers(engine: &Engine) {
    let rows: Vec<_> = engine
        .managers()
        .iter()
        .map(|manager| {
            let meta = manager.meta();
            let (status, style) = if !manager.is_available() {
                ("not installed", DIM)
            } else if engine.is_active(manager.as_ref()) {
                ("ready", GOOD)
            } else {
                ("disabled", WARN)
            };
            let supports = manager
                .capabilities()
                .iter()
                .map(|kind| kind.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let rank = engine
                .config()
                .install
                .prefers(&meta.id)
                .then(|| format!("#{}", engine.config().install.rank(&meta.id) + 1));
            (
                meta.id.clone(),
                meta.name.clone(),
                status,
                style,
                supports,
                rank,
            )
        })
        .collect();
    let id_width = rows
        .iter()
        .map(|r| r.0.chars().count())
        .max()
        .unwrap_or(0)
        .max(2);
    let name_width = rows
        .iter()
        .map(|r| r.1.chars().count())
        .max()
        .unwrap_or(0)
        .max(4);
    let status_width = "not installed".len();
    let any_preferred = rows.iter().any(|r| r.5.is_some());
    let prefer_head = if any_preferred { "PREFER  " } else { "" };
    println!(
        "{BOLD}{:id_width$}  {:name_width$}  {:status_width$}  {prefer_head}SUPPORTS{BOLD:#}",
        "ID", "NAME", "STATUS"
    );
    for (id, name, status, style, supports, rank) in rows {
        let prefer = if any_preferred {
            format!("{ACCENT}{:6}{ACCENT:#}  ", rank.unwrap_or_default())
        } else {
            String::new()
        };
        println!(
            "{id:id_width$}  {name:name_width$}  {style}{status:status_width$}{style:#}  {prefer}{DIM}{supports}{DIM:#}"
        );
    }
}

/// One automation, ready to print.
pub(crate) struct AutomationRow {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) enabled: bool,
    pub(crate) description: String,
    /// "next in 3 h", "ran 2 days ago".
    pub(crate) when: String,
}

/// Prints every automation and whether the background service runs them.
pub(crate) fn automations(rows: &[AutomationRow], running: bool, enabled: bool) {
    match (running, enabled) {
        (true, _) => println!("{GOOD}●{GOOD:#} Running in the background"),
        (false, true) => {
            println!("{WARN}●{WARN:#} Not running. Start it with `upgr daemon`, or open the app.");
        }
        (false, false) => println!(
            "{WARN}●{WARN:#} Background mode is off, so automations don't run. \
             Turn it on in the app's Automations page."
        ),
    }
    if rows.is_empty() {
        println!("No automations.");
        return;
    }
    for row in rows {
        let (mark, style) = if row.enabled {
            ("●", GOOD)
        } else {
            ("○", DIM)
        };
        println!(
            "\n{style}{mark}{style:#} {BOLD}{}{BOLD:#} {DIM}({}){DIM:#}  {ACCENT}{}{ACCENT:#}",
            row.name,
            row.id,
            if row.enabled {
                row.when.as_str()
            } else {
                "off"
            }
        );
        println!("  {DIM}{}{DIM:#}", row.description);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_text() {
        assert_eq!(fit("short", 10), "short");
        assert_eq!(fit("a long description", 9), "a long...");
        assert_eq!(fit("ünïcödé", 5), "ün...");
    }
}
