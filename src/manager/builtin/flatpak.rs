//! Flatpak applications.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

const COLUMNS: &str = "--columns=application,version,name,description";

/// Sandboxed desktop apps via `flatpak`. It escalates through polkit by itself.
pub(crate) struct Flatpak {
    meta: Meta,
    available: bool,
}

impl Flatpak {
    pub(crate) fn detect() -> Self {
        Self::new(which("flatpak").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "flatpak",
                "Flatpak",
                "Sandboxed desktop apps, mostly from Flathub",
                Category::Apps,
            ),
            available,
        }
    }
}

impl Manager for Flatpak {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let flatpak = |args: &[&str]| CommandSpec::new("flatpak").args(args.iter().copied());
        let unattended = |spec: CommandSpec| {
            if opts.assume_yes {
                spec.args(["-y", "--noninteractive"])
            } else {
                spec
            }
        };
        let spec = match op {
            Operation::Search(query) => flatpak(&["search", COLUMNS, query]),
            Operation::Installed => flatpak(&["list", "--app", COLUMNS]),
            Operation::Updates => {
                flatpak(&["remote-ls", "--updates", "--columns=application,version"])
            }
            Operation::Refresh => flatpak(&["update", "--appstream"]),
            Operation::Upgrade => unattended(flatpak(&["update"])),
            Operation::Install(packages) => unattended(flatpak(&["install"])).args(packages),
            Operation::Remove(packages) => unattended(flatpak(&["uninstall"])).args(packages),
            Operation::Clean => unattended(flatpak(&["uninstall", "--unused"])),
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        let column = |cols: &[&str], i: usize| cols.get(i).and_then(|value| parse::text(value));
        parse::tab_rows(stdout)
            .map(|cols| {
                let package = Package::named(cols[0]);
                if kind == OpKind::Updates {
                    return package.new_version(column(&cols, 1));
                }
                let description = match (column(&cols, 2), column(&cols, 3)) {
                    (Some(name), Some(summary)) => Some(format!("{name} — {summary}")),
                    (name, summary) => name.or(summary),
                };
                package.version(column(&cols, 1)).description(description)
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
        let flatpak = Flatpak::new(true);
        assert_eq!(
            render(&flatpak, &Operation::Upgrade, true),
            ["flatpak update -y --noninteractive"]
        );
        assert_eq!(
            render(&flatpak, &Operation::Remove(pkgs(&["org.x.Y"])), false),
            ["flatpak uninstall org.x.Y"]
        );
    }

    #[test]
    fn parses_columns() {
        let flatpak = Flatpak::new(true);
        let search = flatpak.parse(
            OpKind::Search,
            "org.mozilla.firefox\t161.0.1\tFirefox\tFast, Private & Safe Web Browser\n",
        );
        assert_eq!(search[0].name, "org.mozilla.firefox");
        assert_eq!(search[0].version.as_deref(), Some("161.0.1"));
        assert_eq!(
            search[0].description.as_deref(),
            Some("Firefox — Fast, Private & Safe Web Browser")
        );
        assert_eq!(flatpak.parse(OpKind::Search, "No matches found\n"), []);
        let updates = flatpak.parse(OpKind::Updates, "org.gnome.Platform\t\norg.x.App\t2.0\n");
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[1].new_version.as_deref(), Some("2.0"));
    }
}
