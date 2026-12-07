//! Python applications installed with pipx.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// Python command-line apps in isolated environments via `pipx`.
pub(crate) struct Pipx {
    meta: Meta,
    available: bool,
}

impl Pipx {
    pub(crate) fn detect() -> Self {
        Self::new(which("pipx").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "pipx",
                "pipx",
                "Python command-line apps in isolated environments",
                Category::Dev,
            ),
            available,
        }
    }
}

impl Manager for Pipx {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let pipx = |args: &[&str]| CommandSpec::new("pipx").args(args.iter().copied());
        Some(match op {
            Operation::Installed => vec![pipx(&["list", "--short"])],
            Operation::Upgrade => vec![pipx(&["upgrade-all"])],
            Operation::Install(packages) => vec![pipx(&["install"]).args(packages)],
            Operation::Remove(packages) => {
                packages.iter().map(|p| pipx(&["uninstall", p])).collect()
            }
            _ => return None,
        })
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        match kind {
            OpKind::Installed => parse::name_version(stdout),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn removes_one_at_a_time() {
        assert_eq!(
            render(
                &Pipx::new(true),
                &Operation::Remove(pkgs(&["a", "b"])),
                false
            ),
            ["pipx uninstall a", "pipx uninstall b"]
        );
        assert!(!Pipx::new(true).supports(OpKind::Search));
    }

    #[test]
    fn parses_list() {
        let packages =
            Pipx::new(true).parse(OpKind::Installed, "blacksheep-cli 0.0.5\ngranian 2.7.4\n");
        assert_eq!(packages[1].name, "granian");
        assert_eq!(packages[1].version.as_deref(), Some("2.7.4"));
    }
}
