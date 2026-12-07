//! Canonical's snap packages.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// Apps and tools via `snap`.
pub(crate) struct Snap {
    meta: Meta,
    available: bool,
}

impl Snap {
    pub(crate) fn detect() -> Self {
        Self::new(which("snap").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "snap",
                "Snap",
                "Apps and tools from the Snap Store",
                Category::Apps,
            ),
            available,
        }
    }
}

impl Manager for Snap {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let snap = |args: &[&str]| CommandSpec::new("snap").args(args.iter().copied());
        let spec = match op {
            Operation::Search(query) => snap(&["find", query]),
            Operation::Installed => snap(&["list"]),
            Operation::Updates => snap(&["refresh", "--list"]),
            Operation::Upgrade => snap(&["refresh"]).root(),
            Operation::Install(packages) => snap(&["install"]).args(packages).root(),
            Operation::Remove(packages) => snap(&["remove"]).args(packages).root(),
            Operation::Refresh | Operation::Clean => return None,
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        parse::table_body(stdout, "Name")
            .filter_map(|line| {
                let words: Vec<&str> = line.split_whitespace().collect();
                let name = *words.first()?;
                let version = words.get(1).map(|v| (*v).to_owned());
                Some(match kind {
                    OpKind::Updates => Package::named(name).new_version(version),
                    OpKind::Search => Package::named(name)
                        .version(version)
                        .description(words.get(4..).map(|rest| rest.join(" "))),
                    _ => Package::named(name).version(version),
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
    fn builds_commands() {
        let snap = Snap::new(true);
        assert_eq!(
            render(&snap, &Operation::Upgrade, false),
            ["# snap refresh"]
        );
        assert_eq!(
            render(&snap, &Operation::Install(pkgs(&["code"])), false),
            ["# snap install code"]
        );
        assert!(!snap.supports(OpKind::Clean));
    }

    #[test]
    fn parses_tables() {
        let snap = Snap::new(true);
        let search = snap.parse(
            OpKind::Search,
            "Name     Version  Publisher   Notes    Summary\ncode     1.95     vscode✓     classic  Code editing. Redefined.\n",
        );
        assert_eq!(search[0].name, "code");
        assert_eq!(
            search[0].description.as_deref(),
            Some("Code editing. Redefined.")
        );
        let installed = snap.parse(
            OpKind::Installed,
            "Name  Version  Rev  Tracking  Publisher  Notes\ncore22  20240111  1122  latest/stable  canonical✓  base\n",
        );
        assert_eq!(installed[0].version.as_deref(), Some("20240111"));
        assert_eq!(snap.parse(OpKind::Updates, "All snaps up to date.\n"), []);
    }
}
