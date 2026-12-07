//! openSUSE and SLE packages via zypper.

use std::fs;

use crate::exec::which;
use crate::manager::parse::{PipeTable, cell};
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// RPM packages via `zypper`.
pub(crate) struct Zypper {
    meta: Meta,
    available: bool,
    rolling: bool,
}

impl Zypper {
    pub(crate) fn detect() -> Self {
        let os_release = fs::read_to_string("/etc/os-release").unwrap_or_default();
        Self::new(which("zypper").is_some(), is_rolling(&os_release))
    }

    /// Rolling releases (Tumbleweed, Slowroll) must upgrade with `dist-upgrade`.
    pub(crate) fn new(available: bool, rolling: bool) -> Self {
        Self {
            meta: Meta::new(
                "zypper",
                "Zypper",
                "openSUSE and SUSE system packages (.rpm)",
                Category::System,
            ),
            available,
            rolling,
        }
    }
}

/// Whether `/etc/os-release` describes a rolling openSUSE release.
fn is_rolling(os_release: &str) -> bool {
    os_release.lines().any(|line| {
        line.strip_prefix("ID=").is_some_and(|id| {
            let id = id.trim_matches('"');
            id.contains("tumbleweed") || id.contains("slowroll")
        })
    })
}

impl Manager for Zypper {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        // Global options such as --non-interactive must precede the command.
        let query = |args: &[&str]| {
            CommandSpec::new("zypper")
                .args(["--non-interactive", "--quiet"])
                .args(args.iter().copied())
        };
        let zypper = |args: &[&str]| {
            CommandSpec::new("zypper")
                .arg_if(opts.assume_yes, "--non-interactive")
                .args(args.iter().copied())
                .root()
        };
        let licenses =
            |spec: CommandSpec| spec.arg_if(opts.assume_yes, "--auto-agree-with-licenses");
        let spec = match op {
            Operation::Search(query_text) => query(&["search", "--type", "package", query_text]),
            Operation::Installed => super::rpm_installed(),
            Operation::Updates => query(&["list-updates"]),
            Operation::Refresh => zypper(&["refresh"]),
            Operation::Upgrade if self.rolling => licenses(zypper(&["dist-upgrade"])),
            Operation::Upgrade => licenses(zypper(&["update"])),
            Operation::Install(packages) => licenses(zypper(&["install"])).args(packages),
            Operation::Remove(packages) => zypper(&["remove", "--clean-deps"]).args(packages),
            Operation::Clean => zypper(&["clean"]),
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        if kind == OpKind::Installed {
            return parse::tab_name_version(stdout);
        }
        let table = PipeTable::parse(stdout);
        let name = table.column("Name");
        let status = table.column("S");
        let summary = table.column("Summary");
        let current = table.column("Current Version");
        let available = table.column("Available Version");
        table
            .rows()
            .iter()
            .filter_map(|row| {
                let package = Package::named(cell(row, name)?);
                Some(match kind {
                    OpKind::Search => package
                        .description(cell(row, summary))
                        .installed(cell(row, status).is_some_and(|s| s.starts_with('i'))),
                    OpKind::Updates => package
                        .version(cell(row, current))
                        .new_version(cell(row, available)),
                    _ => return None,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn rolling_releases_dist_upgrade() {
        assert_eq!(
            render(&Zypper::new(true, true), &Operation::Upgrade, true),
            ["# zypper --non-interactive dist-upgrade --auto-agree-with-licenses"]
        );
        assert_eq!(
            render(&Zypper::new(true, false), &Operation::Upgrade, false),
            ["# zypper update"]
        );
        assert!(is_rolling(
            "NAME=\"openSUSE Tumbleweed\"\nID=\"opensuse-tumbleweed\"\n"
        ));
        assert!(is_rolling("ID=opensuse-slowroll\n"));
        assert!(!is_rolling(
            "ID=\"opensuse-leap\"\nID_LIKE=\"suse opensuse\"\n"
        ));
    }

    #[test]
    fn builds_commands() {
        let zypper = Zypper::new(true, false);
        assert_eq!(
            render(&zypper, &Operation::Search("ripgrep".into()), true),
            ["zypper --non-interactive --quiet search --type package ripgrep"]
        );
        assert_eq!(
            render(&zypper, &Operation::Remove(pkgs(&["vim"])), true),
            ["# zypper --non-interactive remove --clean-deps vim"]
        );
    }

    #[test]
    fn parses_tables() {
        let zypper = Zypper::new(true, true);
        let search = zypper.parse(
            OpKind::Search,
            "S  | Name            | Summary                                  | Type\n---+-----------------+------------------------------------------+--------\ni+ | ripgrep         | A search tool that combines ag with grep | package\n   | ripgrep-zsh-completion | ZSH Completion for ripgrep        | package\n",
        );
        assert_eq!(search.len(), 2);
        assert_eq!(search[0].name, "ripgrep");
        assert!(search[0].installed);
        assert!(!search[1].installed);
        assert_eq!(
            search[1].description.as_deref(),
            Some("ZSH Completion for ripgrep")
        );

        let updates = zypper.parse(
            OpKind::Updates,
            "S | Repository | Name    | Current Version | Available Version | Arch\n--+------------+---------+-----------------+-------------------+-------\nv | repo-oss   | kernel-default | 6.11.3-1.1 | 6.11.5-1.1 | x86_64\n",
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].name, "kernel-default");
        assert_eq!(updates[0].version.as_deref(), Some("6.11.3-1.1"));
        assert_eq!(updates[0].new_version.as_deref(), Some("6.11.5-1.1"));

        let installed = zypper.parse(OpKind::Installed, "bash\t5.2.37-1.1\n");
        assert_eq!(installed[0].version.as_deref(), Some("5.2.37-1.1"));
    }
}
