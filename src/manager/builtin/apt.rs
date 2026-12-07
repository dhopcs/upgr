//! Debian and Ubuntu packages via APT.

use std::sync::LazyLock;

use regex::Regex;

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

static UPGRADABLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([^/\s]+)/\S+\s+(\S+)\s+\S+\s+\[upgradable from: ([^\]]+)\]")
        .expect("valid regex")
});

/// `.deb` packages via `apt-get`, `apt-cache` and `dpkg-query`.
pub(crate) struct Apt {
    meta: Meta,
    available: bool,
}

impl Apt {
    pub(crate) fn detect() -> Self {
        Self::new(which("apt-get").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "apt",
                "APT",
                "Debian and Ubuntu system packages (.deb)",
                Category::System,
            ),
            available,
        }
    }
}

impl Manager for Apt {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let apt_get = |args: &[&str]| {
            let spec = CommandSpec::new("apt-get")
                .args(args.iter().copied())
                .root();
            if opts.assume_yes {
                spec.env("DEBIAN_FRONTEND", "noninteractive").arg("-y")
            } else {
                spec
            }
        };
        let update = || CommandSpec::new("apt-get").arg("update").root();
        Some(match op {
            Operation::Search(query) => vec![CommandSpec::new("apt-cache").args(["search", query])],
            Operation::Installed => {
                vec![CommandSpec::new("dpkg-query").args(["-W", "-f=${Package}\\t${Version}\\n"])]
            }
            Operation::Updates => vec![CommandSpec::new("apt").args(["list", "--upgradable"])],
            Operation::Refresh => vec![update()],
            Operation::Upgrade => vec![update(), apt_get(&["upgrade"])],
            Operation::Install(packages) => vec![apt_get(&["install"]).args(packages)],
            Operation::Remove(packages) => vec![apt_get(&["remove"]).args(packages)],
            Operation::Clean => vec![apt_get(&["autoremove"]), apt_get(&["clean"])],
        })
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        match kind {
            OpKind::Search => parse::lines(stdout)
                .filter_map(|line| {
                    let (name, description) = line.split_once(" - ")?;
                    Some(Package::named(name.trim()).description(parse::text(description)))
                })
                .collect(),
            OpKind::Installed => parse::tab_name_version(stdout),
            OpKind::Updates => parse::lines(stdout)
                .filter_map(|line| UPGRADABLE.captures(line))
                .map(|caps| {
                    Package::named(&caps[1])
                        .version(Some(caps[3].to_owned()))
                        .new_version(Some(caps[2].to_owned()))
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn upgrade_updates_first() {
        let apt = Apt::new(true);
        assert_eq!(
            render(&apt, &Operation::Upgrade, true),
            [
                "# apt-get update",
                "# DEBIAN_FRONTEND=noninteractive apt-get upgrade -y"
            ]
        );
        assert_eq!(
            render(&apt, &Operation::Install(pkgs(&["vim"])), false),
            ["# apt-get install vim"]
        );
    }

    #[test]
    fn parses_outputs() {
        let apt = Apt::new(true);
        let search = apt.parse(
            OpKind::Search,
            "ripgrep - Recursively searches directories\n",
        );
        assert_eq!(search[0].name, "ripgrep");
        assert_eq!(
            search[0].description.as_deref(),
            Some("Recursively searches directories")
        );

        let installed = apt.parse(OpKind::Installed, "bash\t5.2.15-2\nvim\t2:9.0.1378-2\n");
        assert_eq!(installed[1].version.as_deref(), Some("2:9.0.1378-2"));

        let updates = apt.parse(
            OpKind::Updates,
            "Listing...\nbash/stable 5.2.15-2+b7 amd64 [upgradable from: 5.2.15-2+b2]\n",
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].name, "bash");
        assert_eq!(updates[0].version.as_deref(), Some("5.2.15-2+b2"));
        assert_eq!(updates[0].new_version.as_deref(), Some("5.2.15-2+b7"));
    }
}
