//! Python applications installed with `uv tool`.

use std::sync::LazyLock;

use regex::Regex;

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// `name v1.0 [extras] [latest: 1.1]`, followed by `- entrypoint` lines.
static TOOL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([^\s-]\S*) v(\S+)(?:.*\[latest: v?([^\]\s]+)\])?").expect("valid regex")
});

/// Python command-line apps in isolated environments via `uv tool`.
pub(crate) struct Uv {
    meta: Meta,
    available: bool,
}

impl Uv {
    pub(crate) fn detect() -> Self {
        Self::new(which("uv").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "uv",
                "uv tools",
                "Python command-line apps installed with uv",
                Category::Dev,
            ),
            available,
        }
    }
}

impl Manager for Uv {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let uv = |args: &[&str]| CommandSpec::new("uv").args(args.iter().copied());
        Some(match op {
            Operation::Installed => vec![uv(&["tool", "list"])],
            Operation::Updates => vec![uv(&["tool", "list", "--outdated"])],
            Operation::Upgrade => vec![uv(&["tool", "upgrade", "--all"])],
            // `uv tool install` takes a single package.
            Operation::Install(packages) => packages
                .iter()
                .map(|p| uv(&["tool", "install", p]))
                .collect(),
            Operation::Remove(packages) => vec![uv(&["tool", "uninstall"]).args(packages)],
            Operation::Clean => vec![uv(&["cache", "prune"])],
            Operation::Search(_) | Operation::Refresh => return None,
        })
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        parse::lines(stdout)
            .filter_map(|line| TOOL.captures(line))
            .filter_map(|caps| {
                let group = |i: usize| caps.get(i).map(|m| m.as_str().to_owned());
                let package = Package::named(&caps[1]).version(group(2));
                match kind {
                    OpKind::Installed => Some(package),
                    OpKind::Updates => Some(package.new_version(Some(group(3)?))),
                    _ => None,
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
        let uv = Uv::new(true);
        assert_eq!(
            render(&uv, &Operation::Install(pkgs(&["ruff", "httpie"])), true),
            ["uv tool install ruff", "uv tool install httpie"]
        );
        assert_eq!(
            render(&uv, &Operation::Remove(pkgs(&["ruff", "httpie"])), true),
            ["uv tool uninstall ruff httpie"]
        );
        assert!(!uv.supports(OpKind::Search));
    }

    #[test]
    fn parses_outputs() {
        let uv = Uv::new(true);
        let installed = uv.parse(
            OpKind::Installed,
            "tiddl v3.4.4\n- tiddl\nunshackle v7.0.0\n- unshackle\n",
        );
        assert_eq!(installed.len(), 2);
        assert_eq!(installed[1].name, "unshackle");
        assert_eq!(installed[1].version.as_deref(), Some("7.0.0"));

        let updates = uv.parse(
            OpKind::Updates,
            "ruff v0.8.0 [latest: 0.8.2]\n- ruff\nhttpie v3.2.3 [required: <4] [latest: v3.2.4]\n- http\n",
        );
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].new_version.as_deref(), Some("0.8.2"));
        assert_eq!(updates[1].new_version.as_deref(), Some("3.2.4"));
    }
}
