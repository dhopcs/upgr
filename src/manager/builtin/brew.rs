//! Homebrew formulae and casks.

use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

static OUTDATED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+) \(([^)]+)\) (?:<|!=) (\S+)").expect("valid regex"));

/// Where Homebrew installs itself. Apps started from a desktop menu often
/// lack these in `PATH`, because Homebrew is set up by a shell profile.
const PREFIXES: [&str; 3] = [
    "/home/linuxbrew/.linuxbrew/bin/brew",
    "/opt/homebrew/bin/brew",
    "/usr/local/bin/brew",
];

/// Packages via `brew`. Homebrew refuses to run as root, so nothing escalates.
pub(crate) struct Brew {
    meta: Meta,
    program: Option<String>,
}

impl Brew {
    pub(crate) fn detect() -> Self {
        let in_home = dirs::home_dir().map(|home| home.join(".linuxbrew/bin/brew"));
        let program = which("brew").map(|_| "brew".to_owned()).or_else(|| {
            PREFIXES
                .iter()
                .map(PathBuf::from)
                .chain(in_home)
                .find_map(|path| which(path.to_str()?).map(|p| p.display().to_string()))
        });
        Self::new(program)
    }

    /// `program` is how to invoke brew, or `None` when it is not installed.
    pub(crate) fn new(program: Option<String>) -> Self {
        Self {
            meta: Meta::new(
                "brew",
                "Homebrew",
                if cfg!(target_os = "macos") {
                    "Command-line tools, libraries and apps from Homebrew"
                } else {
                    "Command-line tools and libraries from Homebrew"
                },
                Category::Dev,
            ),
            program,
        }
    }
}

impl Manager for Brew {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.program.is_some()
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let brew = |args: &[&str]| {
            CommandSpec::new(self.program.as_deref().unwrap_or("brew")).args(args.iter().copied())
        };
        Some(match op {
            Operation::Search(query) => vec![brew(&["search", query])],
            Operation::Installed => vec![brew(&["list", "--versions"])],
            Operation::Updates => vec![brew(&["outdated", "--verbose"])],
            Operation::Refresh => vec![brew(&["update"])],
            Operation::Upgrade => vec![brew(&["upgrade"])],
            Operation::Install(packages) => vec![brew(&["install"]).args(packages)],
            Operation::Remove(packages) => vec![brew(&["uninstall"]).args(packages)],
            Operation::Clean => vec![brew(&["autoremove"]), brew(&["cleanup"])],
        })
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        match kind {
            // One name per line under `==> Formulae` / `==> Casks` headings,
            // with a check mark after installed ones when printing to a terminal.
            OpKind::Search => parse::lines(stdout)
                .filter(|line| !line.starts_with("==>"))
                .filter_map(|line| {
                    let name = line.trim_end_matches('✔').trim();
                    let single_word = !name.is_empty() && !name.contains(char::is_whitespace);
                    single_word.then(|| Package::named(name).installed(line.ends_with('✔')))
                })
                .collect(),
            // `name 1.0 1.1`: every installed version, oldest first.
            OpKind::Installed => parse::lines(stdout)
                .filter_map(|line| {
                    let mut words = line.split_whitespace();
                    let name = words.next()?;
                    Some(Package::named(name).version(words.last().map(str::to_owned)))
                })
                .collect(),
            OpKind::Updates => parse::lines(stdout)
                .filter_map(|line| OUTDATED.captures(line))
                .map(|caps| {
                    let installed = caps[2].rsplit(", ").next().map(str::to_owned);
                    Package::named(&caps[1])
                        .version(installed)
                        .new_version(Some(caps[3].to_owned()))
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn never_escalates() {
        let brew = Brew::new(Some("brew".into()));
        for op in [
            Operation::Upgrade,
            Operation::Clean,
            Operation::Install(pkgs(&["fd"])),
        ] {
            assert!(render(&brew, &op, true).iter().all(|c| !c.starts_with('#')));
        }
        assert_eq!(
            render(&brew, &Operation::Clean, true),
            ["brew autoremove", "brew cleanup"]
        );
    }

    #[test]
    fn uses_detected_path() {
        let brew = Brew::new(Some("/home/linuxbrew/.linuxbrew/bin/brew".into()));
        assert_eq!(
            render(&brew, &Operation::Upgrade, false),
            ["/home/linuxbrew/.linuxbrew/bin/brew upgrade"]
        );
        assert!(!Brew::new(None).is_available());
    }

    #[test]
    fn parses_outputs() {
        let brew = Brew::new(Some("brew".into()));
        let search = brew.parse(
            OpKind::Search,
            "==> Formulae\nripgrep ✔\nripgrep-all\n\nIf you meant \"rg\" specifically:\n",
        );
        assert_eq!(search.len(), 2);
        assert_eq!(search[0].name, "ripgrep");
        assert!(search[0].installed);
        assert!(!search[1].installed);

        let installed = brew.parse(OpKind::Installed, "fd 10.2.0\nnode 22.11.0 23.3.0\n");
        assert_eq!(installed[1].version.as_deref(), Some("23.3.0"));

        let updates = brew.parse(
            OpKind::Updates,
            "node (22.11.0, 23.2.0) < 23.3.0\nfirefox (132.0) != 133.0\ngit (2.47.0) < 2.47.1 [pinned at 2.47.0]\n",
        );
        assert_eq!(updates.len(), 3);
        assert_eq!(updates[0].version.as_deref(), Some("23.2.0"));
        assert_eq!(updates[0].new_version.as_deref(), Some("23.3.0"));
        assert_eq!(updates[1].name, "firefox");
    }
}
