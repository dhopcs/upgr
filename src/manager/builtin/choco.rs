//! Chocolatey, the community package manager for Windows.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// Packages via `choco`. They install for every user under `ProgramData`,
/// so changes need administrator rights.
pub(crate) struct Choco {
    meta: Meta,
    available: bool,
}

impl Choco {
    pub(crate) fn detect() -> Self {
        Self::new(which("choco").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "choco",
                "Chocolatey",
                "Windows apps and tools from the Chocolatey community repository",
                Category::System,
            ),
            available,
        }
    }
}

impl Manager for Choco {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        // `-r` (limit output) prints `name|version|…` lines without banners.
        let query = |args: &[&str]| {
            CommandSpec::new("choco")
                .args(args.iter().copied())
                .arg("-r")
        };
        let change = |args: &[&str]| {
            CommandSpec::new("choco")
                .args(args.iter().copied())
                .arg_if(opts.assume_yes, "-y")
                .arg_if(opts.assume_yes, "--no-progress")
                .root()
        };
        Some(vec![match op {
            Operation::Search(query_text) => query(&["search", query_text]),
            Operation::Installed => query(&["list"]),
            Operation::Updates => query(&["outdated"]),
            Operation::Upgrade => change(&["upgrade", "all"]),
            Operation::Install(packages) => change(&["install"]).args(packages),
            Operation::Remove(packages) => change(&["uninstall"]).args(packages),
            Operation::Refresh | Operation::Clean => return None,
        }])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        parse::lines(stdout)
            .filter_map(|line| {
                let cols: Vec<&str> = line.split('|').map(str::trim).collect();
                let [name, version, rest @ ..] = cols.as_slice() else {
                    return None;
                };
                let package = Package::named(*name).version(parse::text(version));
                Some(match kind {
                    // name|current|available|pinned
                    OpKind::Updates => {
                        if rest.get(1) == Some(&"true") {
                            return None;
                        }
                        package.new_version(rest.first().and_then(|v| parse::text(v)))
                    }
                    _ => package,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn changes_escalate() {
        let choco = Choco::new(true);
        assert_eq!(
            render(&choco, &Operation::Upgrade, true),
            ["# choco upgrade all -y --no-progress"]
        );
        assert_eq!(
            render(&choco, &Operation::Install(pkgs(&["git"])), false),
            ["# choco install git"]
        );
        assert_eq!(
            render(&choco, &Operation::Installed, true),
            ["choco list -r"]
        );
    }

    #[test]
    fn parses_limited_output() {
        let choco = Choco::new(true);
        let installed = choco.parse(OpKind::Installed, "chocolatey|2.3.0\ngit|2.47.0\n");
        assert_eq!(installed[1].name, "git");
        assert_eq!(installed[1].version.as_deref(), Some("2.47.0"));
        let updates = choco.parse(
            OpKind::Updates,
            "git|2.46.0|2.47.0|false\nnodejs|20.1.0|22.0.0|true\n",
        );
        assert_eq!(updates.len(), 1, "pinned packages are skipped");
        assert_eq!(updates[0].new_version.as_deref(), Some("2.47.0"));
    }
}
