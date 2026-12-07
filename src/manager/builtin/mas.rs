//! Mac App Store apps through `mas`.

use std::sync::LazyLock;

use regex::Regex;

use crate::exec::which;
use crate::manager::{Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package};

/// `497799835  Xcode  (15.2)`, or `(15.1 -> 15.2)` when outdated.
static ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(\d+)\s+(.+?)\s+\(([^)]*?)(?:\s*->\s*([^)]*))?\)\s*$").expect("valid regex")
});

/// Mac App Store apps via `mas`. Apps are identified by their numeric store
/// id, which is what `mas install` takes; the app's name is the description.
pub(crate) struct Mas {
    meta: Meta,
    available: bool,
}

impl Mas {
    pub(crate) fn detect() -> Self {
        Self::new(which("mas").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "mas",
                "App Store",
                "Apps from the Mac App Store, through the mas command",
                Category::Apps,
            ),
            available,
        }
    }
}

impl Manager for Mas {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let mas = |args: &[&str]| CommandSpec::new("mas").args(args.iter().copied());
        Some(vec![match op {
            Operation::Search(query) => mas(&["search", query]),
            Operation::Installed => mas(&["list"]),
            Operation::Updates => mas(&["outdated"]),
            Operation::Upgrade => mas(&["upgrade"]),
            Operation::Install(ids) => mas(&["install"]).args(ids),
            // Removing an app deletes it from /Applications, which needs root.
            Operation::Remove(ids) => mas(&["uninstall"]).args(ids).root(),
            Operation::Refresh | Operation::Clean => return None,
        }])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        stdout
            .lines()
            .filter_map(|line| ROW.captures(line))
            .map(|caps| {
                let group = |i: usize| caps.get(i).map(|m| m.as_str().trim().to_owned());
                let package = Package::named(&caps[1]).description(group(2));
                match (kind, group(4)) {
                    (OpKind::Updates, Some(new)) => {
                        package.version(group(3)).new_version(Some(new))
                    }
                    (OpKind::Updates, None) => package.new_version(group(3)),
                    _ => package.version(group(3)),
                }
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
        let mas = Mas::new(true);
        assert_eq!(render(&mas, &Operation::Upgrade, true), ["mas upgrade"]);
        assert_eq!(
            render(&mas, &Operation::Remove(pkgs(&["497799835"])), true),
            ["# mas uninstall 497799835"]
        );
    }

    #[test]
    fn parses_rows() {
        let mas = Mas::new(true);
        let installed = mas.parse(
            OpKind::Installed,
            "497799835  Xcode           (15.2)\n1295203466 Microsoft Remote Desktop (10.9.5)\n",
        );
        assert_eq!(installed.len(), 2);
        assert_eq!(installed[0].name, "497799835");
        assert_eq!(installed[0].description.as_deref(), Some("Xcode"));
        assert_eq!(
            installed[1].description.as_deref(),
            Some("Microsoft Remote Desktop")
        );
        assert_eq!(installed[1].version.as_deref(), Some("10.9.5"));

        let updates = mas.parse(OpKind::Updates, "497799835 Xcode (15.1 -> 15.2)\n");
        assert_eq!(updates[0].version.as_deref(), Some("15.1"));
        assert_eq!(updates[0].new_version.as_deref(), Some("15.2"));

        let search = mas.parse(OpKind::Search, "   409183694  Keynote  (14.2)\n");
        assert_eq!(search[0].name, "409183694");
    }
}
