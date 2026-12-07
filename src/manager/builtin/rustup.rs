//! Rust toolchains managed by rustup.

use std::sync::LazyLock;

use regex::Regex;

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

static UPDATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(\S+) - update available\s*:\s*(\S+).*->\s*(\S+)").expect("valid regex")
});

/// Rust toolchains via `rustup`.
pub(crate) struct Rustup {
    meta: Meta,
    available: bool,
}

impl Rustup {
    pub(crate) fn detect() -> Self {
        Self::new(which("rustup").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "rustup",
                "rustup",
                "Rust compiler toolchains",
                Category::Dev,
            ),
            available,
        }
    }
}

impl Manager for Rustup {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let rustup = |args: &[&str]| CommandSpec::new("rustup").args(args.iter().copied());
        let spec = match op {
            Operation::Installed => rustup(&["toolchain", "list"]),
            Operation::Updates => rustup(&["check"]),
            Operation::Upgrade => rustup(&["update"]),
            Operation::Install(packages) => rustup(&["toolchain", "install"]).args(packages),
            Operation::Remove(packages) => rustup(&["toolchain", "uninstall"]).args(packages),
            _ => return None,
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        match kind {
            OpKind::Installed => parse::lines(stdout)
                .filter_map(|line| line.split_whitespace().next())
                .map(Package::named)
                .collect(),
            OpKind::Updates => parse::lines(stdout)
                .filter_map(|line| UPDATE.captures(line))
                .map(|caps| {
                    Package::named(&caps[1])
                        .version(Some(caps[2].to_owned()))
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

    #[test]
    fn parses_check_output() {
        let packages = Rustup::new(true).parse(
            OpKind::Updates,
            "stable-x86_64-unknown-linux-gnu - update available: 1.99.0 (abc 2026-10-01) -> 1.100.1 (def 2026-11-25)\n\
             nightly-x86_64-unknown-linux-gnu - up to date: 1.102.0-nightly\n\
             beta-x86_64-unknown-linux-gnu - Update available : 1.101.0-beta.1 -> 1.101.0-beta.2\n",
        );
        assert_eq!(packages.len(), 2);
        assert_eq!(packages[0].version.as_deref(), Some("1.99.0"));
        assert_eq!(packages[0].new_version.as_deref(), Some("1.100.1"));
        assert_eq!(packages[1].new_version.as_deref(), Some("1.101.0-beta.2"));
    }

    #[test]
    fn parses_toolchains() {
        let packages = Rustup::new(true).parse(
            OpKind::Installed,
            "stable-x86_64-unknown-linux-gnu (active, default)\n1.89-x86_64-unknown-linux-gnu\n",
        );
        assert_eq!(packages[0].name, "stable-x86_64-unknown-linux-gnu");
        assert_eq!(packages.len(), 2);
    }
}
