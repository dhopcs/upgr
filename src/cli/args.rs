//! Command-line arguments.

use std::path::PathBuf;

use clap::builder::Styles;
use clap::{ArgAction, Args, CommandFactory, FromArgMatches, Parser, Subcommand};

use super::output::{ACCENT, BAD, BOLD, DIM, GOOD, WARN};

/// One frontend for every package manager.
#[derive(Debug, Parser)]
#[command(name = "upgr", version, about, styles = STYLES)]
pub struct Cli {
    /// Config file to use.
    #[arg(long, global = true, env = "UPGR_CONFIG", value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Show the commands that would run without running them.
    #[arg(short = 'n', long, global = true)]
    pub dry_run: bool,

    /// Answer yes to every prompt, and take the first choice when asked for a source.
    #[arg(short, long, global = true)]
    pub yes: bool,

    /// Log more details to stderr; repeat for more.
    #[arg(short, long, global = true, action = ArgAction::Count)]
    pub verbose: u8,

    /// What to do.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Restricts a command to some sources.
#[derive(Debug, Clone, Default, Args)]
pub struct Selection {
    /// Only use these sources (ids from `upgr sources`, comma-separated).
    #[arg(
        short,
        long = "manager",
        visible_alias = "from",
        value_name = "ID",
        value_delimiter = ','
    )]
    pub managers: Vec<String>,
}

/// Subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Install packages, from whichever source has them.
    ///
    /// Every source is searched for each name. When several have it, the
    /// first one in `[install] prefer` is used, and otherwise you're asked.
    /// Name a source to skip the question: `upgr i flatpak:firefox` or
    /// `upgr i firefox --from flatpak`.
    #[command(visible_aliases = ["i", "add"])]
    Install {
        /// Packages to install, optionally as `source:name`.
        #[arg(required = true, value_name = "PACKAGE")]
        packages: Vec<String>,
        /// Which sources to look in.
        #[command(flatten)]
        select: Selection,
        /// Ask which source to use, even when your preferences settle it.
        #[arg(short, long)]
        ask: bool,
    },

    /// Remove packages, from whichever source installed them.
    #[command(visible_aliases = ["r", "rm", "uninstall"])]
    Remove {
        /// Packages to remove, optionally as `source:name`.
        #[arg(required = true, value_name = "PACKAGE")]
        packages: Vec<String>,
        /// Which sources to look in.
        #[command(flatten)]
        select: Selection,
    },

    /// Search every source for packages.
    #[command(visible_aliases = ["s", "find"])]
    Search {
        /// What to look for.
        query: String,
        /// Which sources to search.
        #[command(flatten)]
        select: Selection,
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },

    /// List installed packages.
    #[command(visible_aliases = ["l", "ls"])]
    List {
        /// Only show packages whose name contains this text.
        filter: Option<String>,
        /// Which sources to list.
        #[command(flatten)]
        select: Selection,
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },

    /// Upgrade everything, one source after another.
    #[command(visible_aliases = ["u", "up"])]
    Upgrade {
        /// Which sources to upgrade.
        #[command(flatten)]
        select: Selection,
    },

    /// List available updates without installing them.
    #[command(visible_aliases = ["o", "outdated"])]
    Updates {
        /// Which sources to check.
        #[command(flatten)]
        select: Selection,
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },

    /// Synchronise package databases.
    #[command(visible_alias = "sync")]
    Refresh {
        /// Which sources to refresh.
        #[command(flatten)]
        select: Selection,
    },

    /// Remove caches and unused dependencies.
    #[command(visible_alias = "c")]
    Clean {
        /// Which sources to clean.
        #[command(flatten)]
        select: Selection,
    },

    /// Show every source, whether it's ready, and what it supports.
    #[command(visible_alias = "managers")]
    Sources {
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },

    /// List automations, when they last ran and when they run next.
    Automations {
        /// Print JSON instead of a list.
        #[arg(long)]
        json: bool,
    },

    /// Inspect or create the config file.
    Config {
        /// What to do with it.
        #[command(subcommand)]
        action: ConfigAction,
    },

    /// Open the graphical interface.
    Gui,

    /// Run in the background: tray icon, notifications and automations.
    ///
    /// Started for you when "Run in the background" is on in the app's
    /// Automations page, and at login if chosen there.
    Daemon,

    /// Print a shell completion script.
    Completions {
        /// Target shell.
        shell: clap_complete::Shell,
    },

    /// Asks for the user's password in a window and prints it, for sudo to
    /// read. The app runs privileged commands with `sudo -A`, which starts
    /// this.
    #[cfg(target_os = "macos")]
    #[command(hide = true)]
    Askpass,

    /// Runs a task's root commands. A task starts it through sudo, pkexec
    /// or the like when one of its commands first needs root, so the
    /// password is asked for once per task.
    #[cfg(unix)]
    #[command(hide = true)]
    Elevate {
        /// Where the task waits for it.
        socket: PathBuf,
    },
}

/// `upgr config` subcommands.
#[derive(Debug, Clone, Copy, Subcommand)]
pub enum ConfigAction {
    /// Print where the config file lives.
    Path,
    /// Write a documented config file with the defaults.
    Init {
        /// Overwrite an existing file.
        #[arg(long)]
        force: bool,
    },
    /// Print the effective configuration.
    Show,
    /// Check the config file for mistakes.
    Check,
    /// Open the config file in $VISUAL or $EDITOR, then check it.
    #[command(visible_alias = "e")]
    Edit,
}

/// Help colors, matching the rest of upgr's terminal output.
const STYLES: Styles = Styles::styled()
    .header(ACCENT)
    .usage(ACCENT)
    .literal(BOLD)
    .placeholder(DIM)
    .valid(GOOD)
    .invalid(WARN)
    .error(BAD);

/// The top-level command list, grouped, with the argument each command takes.
const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "Packages",
        &[
            ("install", "<pkg>..."),
            ("remove", "<pkg>..."),
            ("search", "<term>"),
            ("list", "[filter]"),
        ],
    ),
    (
        "Updates",
        &[
            ("upgrade", ""),
            ("updates", ""),
            ("refresh", ""),
            ("clean", ""),
        ],
    ),
    (
        "Setup",
        &[
            ("sources", ""),
            ("automations", ""),
            ("config", "<action>"),
            ("gui", ""),
            ("daemon", ""),
            ("completions", "<shell>"),
        ],
    ),
];

/// The full command definition, with upgr's grouped top-level help.
pub fn definition() -> clap::Command {
    let cmd = Cli::command();
    let overview = overview(&cmd);
    cmd.help_template(format!(
        "{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n{overview}\
         {ACCENT}Options:{ACCENT:#}\n{{options}}\n\n\
         {DIM}Run without a command to open the app. Add --help to any command for more.{DIM:#}"
    ))
}

/// Parses the process arguments, exiting with help or an error when they don't parse.
pub fn parse() -> Cli {
    let matches = definition().get_matches();
    Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit())
}

/// One line of the overview: names, argument and description.
type Row = (String, String, String);

/// The command list, grouped, with each command's short aliases in front of its name.
fn overview(cmd: &clap::Command) -> String {
    let entries: Vec<(&str, Vec<Row>)> = GROUPS
        .iter()
        .map(|(heading, names)| {
            let rows = names
                .iter()
                .map(|(name, arg)| {
                    let sub = cmd
                        .find_subcommand(name)
                        .expect("GROUPS only names real subcommands");
                    let mut short: Vec<&str> = sub
                        .get_visible_aliases()
                        .filter(|alias| alias.len() <= 2)
                        .collect();
                    short.sort_by_key(|alias| alias.len());
                    short.push(name);
                    let about = sub.get_about().map(ToString::to_string).unwrap_or_default();
                    (short.join(", "), (*arg).to_owned(), about)
                })
                .collect();
            (*heading, rows)
        })
        .collect();
    let width = entries
        .iter()
        .flat_map(|(_, rows)| rows)
        .map(|(names, arg, _)| names.chars().count() + arg.chars().count() + 1)
        .max()
        .unwrap_or(0);
    let mut lines = Vec::new();
    for (heading, rows) in entries {
        lines.push(format!("{ACCENT}{heading}:{ACCENT:#}"));
        for (names, arg, about) in rows {
            let pad = width - names.chars().count() - arg.chars().count();
            lines.push(format!(
                "  {BOLD}{names}{BOLD:#} {DIM}{arg}{DIM:#}{:pad$}  {about}",
                ""
            ));
        }
        lines.push(String::new());
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        definition()
            .try_get_matches_from(args)
            .and_then(|m| Cli::from_arg_matches(&m))
    }

    #[test]
    fn definition_is_consistent() {
        definition().debug_assert();
    }

    #[test]
    fn every_command_is_in_the_overview() {
        let cmd = Cli::command();
        let listed: Vec<&str> = GROUPS
            .iter()
            .flat_map(|(_, names)| names.iter().map(|(name, _)| *name))
            .collect();
        // Hidden commands, like askpass on macOS, stay out of the overview.
        let shown: Vec<_> = cmd
            .get_subcommands()
            .filter(|sub| !sub.is_hide_set())
            .collect();
        for sub in &shown {
            assert!(
                listed.contains(&sub.get_name()),
                "`{}` is missing from GROUPS",
                sub.get_name()
            );
        }
        assert_eq!(listed.len(), shown.len());
        let help = definition().render_help().to_string();
        assert!(help.contains("i, install <pkg>..."), "{help}");
        assert!(help.contains("u, up, upgrade"), "{help}");
    }

    #[test]
    fn parses_manager_lists() {
        let cli = parse(&["upgr", "up", "-m", "pacman,flatpak", "--from", "aur"]).unwrap();
        let Some(Command::Upgrade { select }) = cli.command else {
            panic!("expected upgrade");
        };
        assert_eq!(select.managers, ["pacman", "flatpak", "aur"]);
    }

    #[test]
    fn install_needs_only_packages() {
        assert!(parse(&["upgr", "install"]).is_err());
        let cli = parse(&["upgr", "i", "firefox", "flatpak:foliate", "-a"]).unwrap();
        let Some(Command::Install {
            packages,
            select,
            ask,
        }) = cli.command
        else {
            panic!("expected install");
        };
        assert_eq!(packages, ["firefox", "flatpak:foliate"]);
        assert!(select.managers.is_empty() && ask);
        assert!(parse(&["upgr", "add", "-m", "flatpak", "a", "b"]).is_ok());
    }

    #[test]
    fn shorthands_parse() {
        for args in [
            ["upgr", "r", "x"].as_slice(),
            &["upgr", "s", "x"],
            &["upgr", "l"],
            &["upgr", "u"],
            &["upgr", "o"],
            &["upgr", "c"],
            &["upgr", "sync"],
            &["upgr", "managers"],
            &["upgr", "config", "e"],
        ] {
            assert!(parse(args).is_ok(), "{args:?}");
        }
    }
}
