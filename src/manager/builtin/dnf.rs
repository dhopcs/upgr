//! Fedora and RHEL packages via DNF.

use std::sync::LazyLock;

use regex::Regex;

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

static SEARCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*([^\s:]+)\.[A-Za-z0-9_]+\s+(?::\s+)?(.+)$").expect("valid regex")
});
static UPDATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+)\.[A-Za-z0-9_]+\s+(\S+)\s+\S+$").expect("valid regex"));

/// RPM packages via `dnf` (both dnf4 and dnf5 output formats).
pub(crate) struct Dnf {
    meta: Meta,
    available: bool,
}

impl Dnf {
    pub(crate) fn detect() -> Self {
        Self::new(which("dnf").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "dnf",
                "DNF",
                "Fedora and RHEL system packages (.rpm)",
                Category::System,
            ),
            available,
        }
    }
}

impl Manager for Dnf {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let dnf = |args: &[&str]| {
            CommandSpec::new("dnf")
                .args(args.iter().copied())
                .arg_if(opts.assume_yes, "-y")
                .root()
        };
        Some(match op {
            Operation::Search(query) => vec![CommandSpec::new("dnf").args(["search", "-q", query])],
            Operation::Installed => vec![super::rpm_installed()],
            Operation::Updates => vec![
                CommandSpec::new("dnf")
                    .args(["check-update", "-q"])
                    .ok_codes(&[0, 100]),
            ],
            Operation::Refresh => vec![dnf(&["makecache"])],
            Operation::Upgrade => vec![dnf(&["upgrade"])],
            Operation::Install(packages) => vec![dnf(&["install"]).args(packages)],
            Operation::Remove(packages) => vec![dnf(&["remove"]).args(packages)],
            Operation::Clean => vec![dnf(&["autoremove"]), dnf(&["clean", "all"])],
        })
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        match kind {
            OpKind::Search => parse::lines(stdout)
                .filter_map(|line| SEARCH.captures(line))
                .map(|caps| Package::named(&caps[1]).description(parse::text(&caps[2])))
                .collect(),
            OpKind::Installed => parse::tab_name_version(stdout),
            OpKind::Updates => parse::lines(stdout)
                .filter_map(|line| UPDATE.captures(line))
                .map(|caps| Package::named(&caps[1]).new_version(Some(caps[2].to_owned())))
                .collect(),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::render;

    #[test]
    fn builds_commands() {
        let dnf = Dnf::new(true);
        assert_eq!(
            render(&dnf, &Operation::Upgrade, true),
            ["# dnf upgrade -y"]
        );
        let updates = dnf
            .commands(&Operation::Updates, &Options::default())
            .unwrap();
        assert!(updates[0].is_ok(100));
    }

    #[test]
    fn parses_dnf4_and_dnf5_search() {
        let dnf = Dnf::new(true);
        let dnf4 = dnf.parse(
            OpKind::Search,
            "ripgrep.x86_64 : Line oriented search tool\n",
        );
        let dnf5 = dnf.parse(
            OpKind::Search,
            "Matched fields: name (exact)\n ripgrep.x86_64\tLine oriented search tool\n",
        );
        for packages in [dnf4, dnf5] {
            assert_eq!(packages.len(), 1);
            assert_eq!(packages[0].name, "ripgrep");
            assert_eq!(
                packages[0].description.as_deref(),
                Some("Line oriented search tool")
            );
        }
    }

    #[test]
    fn parses_updates() {
        let packages = Dnf::new(true).parse(
            OpKind::Updates,
            "\nkernel.x86_64    6.8.9-300.fc40    updates\nvim-enhanced.x86_64  2:9.1.393-1.fc40  updates\n",
        );
        assert_eq!(packages.len(), 2);
        assert_eq!(packages[1].name, "vim-enhanced");
        assert_eq!(packages[1].new_version.as_deref(), Some("2:9.1.393-1.fc40"));
    }
}
