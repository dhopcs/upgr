//! Scoop, the per-user installer for Windows.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, columns,
};

/// Command-line tools and apps via `scoop`. Everything lives in the user's
/// profile, so nothing escalates.
pub(crate) struct Scoop {
    meta: Meta,
    available: bool,
}

impl Scoop {
    pub(crate) fn detect() -> Self {
        Self::new(which("scoop").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "scoop",
                "Scoop",
                "Command-line tools and apps installed for you alone, without administrator rights",
                Category::Dev,
            ),
            available,
        }
    }
}

impl Manager for Scoop {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let scoop = |args: &[&str]| CommandSpec::new("scoop").args(args.iter().copied());
        Some(vec![match op {
            Operation::Search(query) => scoop(&["search", query]),
            Operation::Installed => scoop(&["list"]),
            Operation::Updates => scoop(&["status"]),
            Operation::Refresh => scoop(&["update"]),
            // Scoop reads `*` itself; no shell is involved.
            Operation::Upgrade => scoop(&["update", "*"]),
            Operation::Install(packages) => scoop(&["install"]).args(packages),
            Operation::Remove(packages) => scoop(&["uninstall"]).args(packages),
            Operation::Clean => scoop(&["cleanup", "*", "--cache"]),
        }])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        let cell = |row: &[String], i: usize| row.get(i).filter(|c| !c.is_empty()).cloned();
        columns::rows(stdout)
            .into_iter()
            .map(|row| {
                let package = Package::named(&row[0]).version(cell(&row, 1));
                match kind {
                    // Name, Installed Version, Latest Version, Missing Dependencies, Info
                    OpKind::Updates => package.new_version(cell(&row, 2)),
                    // Name, Version, Source, Binaries
                    OpKind::Search => {
                        package.description(cell(&row, 2).map(|b| format!("from {b}")))
                    }
                    _ => package,
                }
            })
            .filter(|p| kind != OpKind::Updates || p.new_version.is_some())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn builds_commands() {
        let scoop = Scoop::new(true);
        let upgrade = scoop
            .commands(&Operation::Upgrade, &Options::default())
            .unwrap_or_default();
        assert_eq!(upgrade[0].args, ["update", "*"]);
        assert!(!upgrade[0].root);
        assert_eq!(
            render(&scoop, &Operation::Remove(pkgs(&["git", "7zip"])), false),
            ["scoop uninstall git 7zip"]
        );
    }

    #[test]
    fn parses_tables() {
        let scoop = Scoop::new(true);
        let installed = scoop.parse(
            OpKind::Installed,
            "Installed apps:\n\nName  Version Source Updated             Info\n\
             ----  ------- ------ -------             ----\n\
             7zip  24.08   main   2024-09-01 10:00:00\n\
             git   2.47.0  main   2024-10-08 09:12:44\n",
        );
        assert_eq!(installed.len(), 2);
        assert_eq!(installed[1].name, "git");
        assert_eq!(installed[1].version.as_deref(), Some("2.47.0"));

        let updates = scoop.parse(
            OpKind::Updates,
            "Name Installed Version Latest Version Missing Dependencies Info\n\
             ---- ----------------- -------------- -------------------- ----\n\
             git  2.46.0            2.47.0\n\
             vim  9.1               \u{20}                                    Held package\n",
        );
        assert_eq!(updates.len(), 1, "{updates:?}");
        assert_eq!(updates[0].new_version.as_deref(), Some("2.47.0"));
    }
}
