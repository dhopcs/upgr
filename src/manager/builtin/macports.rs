//! MacPorts.

use std::sync::LazyLock;

use regex::Regex;

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// `  name @1.2.3_0+variant (active)`
static INSTALLED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s+(\S+)\s+@(\S+?)(?:[+]\S*)?(\s+\(active\))?\s*$").expect("valid regex")
});
/// `name   1.2.3_0 < 1.2.4_0`
static OUTDATED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+)\s+(\S+)\s+[<!=]+\s+(\S+)").expect("valid regex"));
/// `name @1.2.3 (category, category)`
static SEARCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+)\s+@(\S+)(?:\s+\(.*\))?\s*$").expect("valid regex"));

/// Where MacPorts installs itself; apps opened from Finder lack it in `PATH`.
const PREFIX: &str = "/opt/local/bin/port";

/// Ports via `port`. They live under `/opt/local`, owned by root.
pub(crate) struct MacPorts {
    meta: Meta,
    program: Option<String>,
}

impl MacPorts {
    pub(crate) fn detect() -> Self {
        let program = which("port")
            .map(|_| "port".to_owned())
            .or_else(|| which(PREFIX).map(|_| PREFIX.to_owned()));
        Self::new(program)
    }

    /// `program` is how to invoke port, or `None` when it is not installed.
    pub(crate) fn new(program: Option<String>) -> Self {
        Self {
            meta: Meta::new(
                "macports",
                "MacPorts",
                "Open-source software for macOS, built by the MacPorts project",
                Category::System,
            ),
            program,
        }
    }
}

impl Manager for MacPorts {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.program.is_some()
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let port = |args: &[&str]| {
            CommandSpec::new(self.program.as_deref().unwrap_or("port")).args(args.iter().copied())
        };
        // `-N`: non-interactive, take the default answer to every question.
        let change = |args: &[&str]| {
            let spec = port(&[]).arg_if(opts.assume_yes, "-N");
            spec.args(args.iter().copied()).root()
        };
        Some(vec![match op {
            Operation::Search(query) => port(&["-q", "search", "--name", query]),
            Operation::Installed => port(&["-q", "installed"]),
            Operation::Updates => port(&["-q", "outdated"]),
            Operation::Refresh => change(&["selfupdate"]),
            Operation::Upgrade => change(&["upgrade", "outdated"]),
            Operation::Install(packages) => change(&["install"]).args(packages),
            Operation::Remove(packages) => change(&["uninstall"]).args(packages),
            Operation::Clean => change(&["reclaim"]),
        }])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        match kind {
            OpKind::Installed => {
                let rows: Vec<_> = stdout
                    .lines()
                    .filter_map(|l| INSTALLED.captures(l))
                    .collect();
                // Several versions of a port can be installed; only one is active.
                let any_active = rows.iter().any(|caps| caps.get(3).is_some());
                rows.iter()
                    .filter(|caps| !any_active || caps.get(3).is_some())
                    .map(|caps| Package::named(&caps[1]).version(Some(caps[2].to_owned())))
                    .collect()
            }
            OpKind::Updates => parse::lines(stdout)
                .filter_map(|line| OUTDATED.captures(line))
                .map(|caps| {
                    Package::named(&caps[1])
                        .version(Some(caps[2].to_owned()))
                        .new_version(Some(caps[3].to_owned()))
                })
                .collect(),
            OpKind::Search => {
                let mut packages: Vec<Package> = Vec::new();
                for line in stdout.lines() {
                    if let Some(caps) = SEARCH.captures(line) {
                        packages.push(Package::named(&caps[1]).version(Some(caps[2].to_owned())));
                    } else if line.starts_with(char::is_whitespace)
                        && let Some(last) = packages.last_mut()
                        && last.description.is_none()
                    {
                        last.description = parse::text(line);
                    }
                }
                packages
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn changes_escalate() {
        let port = MacPorts::new(Some(PREFIX.into()));
        assert_eq!(
            render(&port, &Operation::Upgrade, true),
            ["# /opt/local/bin/port -N upgrade outdated"]
        );
        assert_eq!(
            render(&port, &Operation::Install(pkgs(&["wget"])), false),
            ["# /opt/local/bin/port install wget"]
        );
        assert!(!MacPorts::new(None).is_available());
    }

    #[test]
    fn parses_outputs() {
        let port = MacPorts::new(Some("port".into()));
        let installed = port.parse(
            OpKind::Installed,
            "  gettext @0.21_0 (active)\n  python311 @3.11.7_0+lto+optimizations\n  python311 @3.11.8_0+lto+optimizations (active)\n",
        );
        assert_eq!(installed.len(), 2, "{installed:?}");
        assert_eq!(installed[1].version.as_deref(), Some("3.11.8_0"));

        let updates = port.parse(
            OpKind::Updates,
            "gettext                        0.21_0 < 0.22_0\n",
        );
        assert_eq!(updates[0].new_version.as_deref(), Some("0.22_0"));

        let search = port.parse(
            OpKind::Search,
            "python311 @3.11.8 (lang)\n    An interpreted, object-oriented programming language\n\nwget @1.24.5 (net, www)\n    internet file retriever\n",
        );
        assert_eq!(search.len(), 2);
        assert_eq!(
            search[1].description.as_deref(),
            Some("internet file retriever")
        );
    }
}
