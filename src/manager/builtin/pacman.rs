//! Arch Linux's pacman.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// Official Arch Linux repositories via `pacman`.
pub(crate) struct Pacman {
    meta: Meta,
    available: bool,
    checkupdates: bool,
}

impl Pacman {
    pub(crate) fn detect() -> Self {
        Self::new(which("pacman").is_some(), which("checkupdates").is_some())
    }

    /// `checkupdates` lists updates against a temporary database copy, avoiding partial upgrades.
    pub(crate) fn new(available: bool, checkupdates: bool) -> Self {
        Self {
            meta: Meta::new(
                "pacman",
                "Pacman",
                "Arch Linux system packages from the official repositories",
                Category::System,
            ),
            available,
            checkupdates,
        }
    }
}

impl Manager for Pacman {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let pacman = |args: &[&str]| CommandSpec::new("pacman").args(args.iter().copied());
        let confirm = |spec: CommandSpec| spec.root().arg_if(opts.assume_yes, "--noconfirm");
        let spec = match op {
            Operation::Search(query) => pacman(&["-Ss", query]),
            Operation::Installed => pacman(&["-Q"]),
            Operation::Updates if self.checkupdates => CommandSpec::new("checkupdates"),
            Operation::Updates => pacman(&["-Qu"]),
            Operation::Refresh => return None,
            Operation::Upgrade => confirm(pacman(&["-Syu"])),
            Operation::Install(packages) => confirm(pacman(&["-S", "--needed"]).args(packages)),
            Operation::Remove(packages) => confirm(pacman(&["-Rns"]).args(packages)),
            Operation::Clean => confirm(pacman(&["-Sc"])),
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        parse::pacman(kind, stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn builds_commands() {
        let pacman = Pacman::new(true, true);
        assert_eq!(
            render(&pacman, &Operation::Upgrade, true),
            ["# pacman -Syu --noconfirm"]
        );
        assert_eq!(
            render(&pacman, &Operation::Upgrade, false),
            ["# pacman -Syu"]
        );
        assert_eq!(
            render(&pacman, &Operation::Updates, false),
            ["checkupdates"]
        );
        assert_eq!(
            render(&Pacman::new(true, false), &Operation::Updates, false),
            ["pacman -Qu"]
        );
        assert_eq!(
            render(&pacman, &Operation::Install(pkgs(&["a", "b"])), false),
            ["# pacman -S --needed a b"]
        );
        assert!(!pacman.supports(OpKind::Refresh));
    }

    #[test]
    fn parses_queries() {
        let pacman = Pacman::new(true, true);
        let search = pacman.parse(
            OpKind::Search,
            "extra/ripgrep 16.0.0-1 [installed]\n    A search tool that combines the usability of ag with the raw speed of grep\n",
        );
        assert_eq!(search[0].name, "ripgrep");
        assert!(search[0].installed);
        let updates = pacman.parse(OpKind::Updates, "audit 4.2.1-1 -> 4.2.2-1\n");
        assert_eq!(updates[0].new_version.as_deref(), Some("4.2.2-1"));
    }
}
