//! Rust binaries installed with `cargo install`.

use std::sync::LazyLock;

use regex::Regex;

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

static SEARCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^(\S+) = "([^"]+)"\s*(?:#\s*(.*))?$"#).expect("valid regex"));
static INSTALLED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+) v(\S+?)(?: \(.*\))?:$").expect("valid regex"));
static OUTDATED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+)\s+v(\S+)\s+v(\S+)\s+Yes$").expect("valid regex"));

/// Crates from crates.io. Listing and applying updates needs `cargo-update`.
pub(crate) struct Cargo {
    meta: Meta,
    available: bool,
    install_update: bool,
}

impl Cargo {
    pub(crate) fn detect() -> Self {
        Self::new(
            which("cargo").is_some(),
            which("cargo-install-update").is_some(),
        )
    }

    pub(crate) fn new(available: bool, install_update: bool) -> Self {
        Self {
            meta: Meta::new(
                "cargo",
                "Cargo",
                "Rust command-line tools from crates.io",
                Category::Dev,
            ),
            available,
            install_update,
        }
    }
}

impl Manager for Cargo {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let cargo = |args: &[&str]| CommandSpec::new("cargo").args(args.iter().copied());
        let spec = match op {
            Operation::Search(query) => cargo(&["search", "--limit", "25", query]),
            Operation::Installed => cargo(&["install", "--list"]),
            Operation::Updates if self.install_update => cargo(&["install-update", "--list"]),
            Operation::Upgrade if self.install_update => cargo(&["install-update", "--all"]),
            Operation::Install(packages) => cargo(&["install"]).args(packages),
            Operation::Remove(packages) => cargo(&["uninstall"]).args(packages),
            _ => return None,
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        let pattern = match kind {
            OpKind::Search => &SEARCH,
            OpKind::Installed => &INSTALLED,
            OpKind::Updates => &OUTDATED,
            _ => return Vec::new(),
        };
        parse::lines(stdout)
            .filter_map(|line| pattern.captures(line))
            .map(|caps| {
                let group = |i: usize| caps.get(i).and_then(|m| parse::text(m.as_str()));
                let package = Package::named(&caps[1]).version(group(2));
                match kind {
                    OpKind::Search => package.description(group(3)),
                    OpKind::Updates => package.new_version(group(3)),
                    _ => package,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::render;

    #[test]
    fn updates_need_cargo_update() {
        assert!(!Cargo::new(true, false).supports(OpKind::Upgrade));
        assert_eq!(
            render(&Cargo::new(true, true), &Operation::Upgrade, false),
            ["cargo install-update --all"]
        );
    }

    #[test]
    fn parses_outputs() {
        let cargo = Cargo::new(true, true);
        let installed = cargo.parse(
            OpKind::Installed,
            "cargo-chef v0.1.78:\n    cargo-chef\nupgr v0.1.0 (/home/me/upgr):\n    upgr\n",
        );
        assert_eq!(installed.len(), 2);
        assert_eq!(installed[1].version.as_deref(), Some("0.1.0"));

        let search = cargo.parse(
            OpKind::Search,
            "ripgrep = \"16.0.0\"       # line-oriented search tool\n... and 872 crates more\n",
        );
        assert_eq!(search.len(), 1);
        assert_eq!(
            search[0].description.as_deref(),
            Some("line-oriented search tool")
        );

        let updates = cargo.parse(
            OpKind::Updates,
            "Package   Installed  Latest   Needs update\nripgrep   v13.0.0    v14.1.0  Yes\nbat       v0.24.0    v0.24.0  No\n",
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].new_version.as_deref(), Some("14.1.0"));
    }
}
