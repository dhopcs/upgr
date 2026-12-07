//! macOS system updates through `softwareupdate`.

use std::sync::LazyLock;

use regex::Regex;

use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, columns, parse,
};

static LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*\*\s*Label:\s*(.+?)\s*$").expect("valid regex"));
static TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*Title:\s*(.*?),\s*Version:\s*([^,]+)").expect("valid regex"));

const PROGRAM: &str = "/usr/sbin/softwareupdate";

/// macOS itself, Safari and other Apple updates. Installing them needs root.
pub(crate) struct SoftwareUpdate {
    meta: Meta,
    available: bool,
}

impl SoftwareUpdate {
    pub(crate) fn detect() -> Self {
        Self::new(std::path::Path::new(PROGRAM).exists())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "softwareupdate",
                "macOS",
                "Updates to macOS, Safari and other software from Apple",
                Category::System,
            ),
            available,
        }
    }
}

impl Manager for SoftwareUpdate {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let tool = |args: &[&str]| CommandSpec::new(PROGRAM).args(args.iter().copied());
        let install = |args: &[&str]| {
            tool(&["--install"])
                .args(args.iter().copied())
                .arg_if(opts.assume_yes, "--agree-to-license")
                .root()
        };
        Some(vec![match op {
            // What has been installed so far; macOS itself isn't a package.
            Operation::Installed => tool(&["--history"]),
            Operation::Updates => tool(&["--list"]),
            Operation::Upgrade => install(&["--all"]),
            Operation::Install(labels) => install(&[]).args(labels),
            _ => return None,
        }])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        match kind {
            // Display Name, Version, Date
            OpKind::Installed => columns::rows(stdout)
                .into_iter()
                .map(|row| Package::named(&row[0]).version(row.get(1).and_then(|v| parse::text(v))))
                .collect(),
            OpKind::Updates => {
                let mut packages: Vec<Package> = Vec::new();
                for line in stdout.lines() {
                    if let Some(caps) = LABEL.captures(line) {
                        packages.push(Package::named(&caps[1]));
                    } else if let (Some(caps), Some(last)) =
                        (TITLE.captures(line), packages.last_mut())
                    {
                        last.description = parse::text(&caps[1]);
                        last.new_version = parse::text(&caps[2]);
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
    use crate::manager::testing::render;

    #[test]
    fn installs_as_root() {
        let tool = SoftwareUpdate::new(true);
        assert_eq!(
            render(&tool, &Operation::Upgrade, true),
            ["# /usr/sbin/softwareupdate --install --all --agree-to-license"]
        );
        assert!(!tool.supports(OpKind::Remove));
    }

    #[test]
    fn parses_list_and_history() {
        let tool = SoftwareUpdate::new(true);
        let updates = tool.parse(
            OpKind::Updates,
            "Software Update Tool\n\nFinding available software\n\
             Software Update found the following new or updated software:\n\
             * Label: macOS Sonoma 14.4-23E214\n\
             \tTitle: macOS Sonoma 14.4, Version: 14.4, Size: 1234567K, Recommended: YES, Action: restart,\n\
             * Label: Safari17.4MontereyAuto-17.4\n\
             \tTitle: Safari, Version: 17.4, Size: 158000K, Recommended: YES,\n",
        );
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].name, "macOS Sonoma 14.4-23E214");
        assert_eq!(updates[0].description.as_deref(), Some("macOS Sonoma 14.4"));
        assert_eq!(updates[1].new_version.as_deref(), Some("17.4"));

        let history = tool.parse(
            OpKind::Installed,
            "Display Name                    Version    Date\n\
             ------------                    -------    ----\n\
             macOS Sonoma 14.3.1             14.3.1     02/09/2024, 10:00:00\n",
        );
        assert_eq!(history[0].name, "macOS Sonoma 14.3.1");
        assert_eq!(history[0].version.as_deref(), Some("14.3.1"));
    }
}
