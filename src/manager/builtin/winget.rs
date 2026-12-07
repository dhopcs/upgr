//! The Windows Package Manager.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, columns,
};

/// `APPINSTALLER_CLI_ERROR_NO_APPLICATIONS_FOUND`: a search or list matched nothing.
const NO_MATCH: i32 = 0x8A15_0014_u32.cast_signed();
/// `APPINSTALLER_CLI_ERROR_UPDATE_NOT_APPLICABLE`: there was nothing to upgrade.
const NOTHING_TO_UPGRADE: i32 = 0x8A15_002B_u32.cast_signed();

/// Apps and tools via `winget`, including the Microsoft Store source.
///
/// Nothing escalates: installers that need administrator rights ask for
/// them with a UAC prompt of their own.
pub(crate) struct Winget {
    meta: Meta,
    available: bool,
}

impl Winget {
    pub(crate) fn detect() -> Self {
        Self::new(which("winget").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "winget",
                "WinGet",
                "Windows apps from the winget community repository and the Microsoft Store",
                Category::System,
            ),
            available,
        }
    }
}

impl Manager for Winget {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        // Queries run without a terminal, so the one-time source agreement
        // (the Store's terms) can't be answered by hand.
        let query = |args: &[&str]| {
            CommandSpec::new("winget")
                .args(args.iter().copied())
                .args(["--accept-source-agreements", "--disable-interactivity"])
                .ok_codes(&[0, NO_MATCH])
        };
        let change = |args: &[&str]| {
            let spec = CommandSpec::new("winget").args(args.iter().copied());
            if opts.assume_yes {
                spec.args([
                    "--accept-source-agreements",
                    "--accept-package-agreements",
                    "--disable-interactivity",
                    "--silent",
                ])
            } else {
                spec
            }
        };
        let each = |verb: &'static str, packages: &[String]| {
            packages
                .iter()
                .map(|id| change(&[verb, "--id", id, "--exact"]))
                .collect()
        };
        Some(match op {
            Operation::Search(term) => vec![query(&["search", "--query", term])],
            Operation::Installed => vec![query(&["list"])],
            Operation::Updates => vec![query(&["upgrade"])],
            Operation::Refresh => vec![CommandSpec::new("winget").args(["source", "update"])],
            Operation::Upgrade => {
                vec![change(&["upgrade", "--all"]).ok_codes(&[0, NOTHING_TO_UPGRADE])]
            }
            Operation::Install(packages) => each("install", packages),
            Operation::Remove(packages) => each("uninstall", packages),
            Operation::Clean => return None,
        })
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        let cell = |row: &[String], i: usize| {
            row.get(i)
                .map(|cell| cell.trim_end_matches('…').trim())
                .filter(|cell| !cell.is_empty())
                .map(str::to_owned)
        };
        columns::rows(stdout)
            .into_iter()
            .filter(|row| row.len() >= 3 && !row[1].contains(' '))
            .map(|row| {
                // Name, Id, Version, then Match (search) or Available (list, upgrade).
                let package = Package::named(&row[1])
                    .description(cell(&row, 0))
                    .version(cell(&row, 2).filter(|v| v != "Unknown"));
                match kind {
                    OpKind::Updates => package.new_version(cell(&row, 3)),
                    _ => package,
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
        let winget = Winget::new(true);
        assert_eq!(
            render(&winget, &Operation::Upgrade, true),
            [
                "winget upgrade --all --accept-source-agreements --accept-package-agreements \
                 --disable-interactivity --silent"
            ]
        );
        assert_eq!(
            render(
                &winget,
                &Operation::Install(pkgs(&["Git.Git", "7zip.7zip"])),
                false
            ),
            [
                "winget install --id Git.Git --exact",
                "winget install --id 7zip.7zip --exact"
            ]
        );
        let search = winget
            .commands(&Operation::Search("fire".into()), &Options::default())
            .unwrap_or_default();
        assert!(search[0].is_ok(NO_MATCH));
        assert!(!winget.supports(OpKind::Clean));
        assert!(
            render(&winget, &Operation::Upgrade, true)
                .iter()
                .all(|c| !c.starts_with('#')),
            "installers elevate themselves"
        );
    }

    #[test]
    fn parses_tables() {
        let winget = Winget::new(true);
        let updates = winget.parse(
            OpKind::Updates,
            "Name               Id               Version  Available Source\n\
             -------------------------------------------------------------\n\
             Mozilla Firefox    Mozilla.Firefox  132.0    133.0     winget\n\
             Some Long App Nam… Vendor.SomeLon…  Unknown  2.0       winget\n\
             2 upgrades available.\n",
        );
        assert_eq!(updates.len(), 2, "{updates:?}");
        assert_eq!(updates[0].name, "Mozilla.Firefox");
        assert_eq!(updates[0].description.as_deref(), Some("Mozilla Firefox"));
        assert_eq!(updates[0].version.as_deref(), Some("132.0"));
        assert_eq!(updates[0].new_version.as_deref(), Some("133.0"));
        assert_eq!(updates[1].version, None);

        let search = winget.parse(
            OpKind::Search,
            "Name     Id          Version Match        Source\n\
             ------------------------------------------------\n\
             Firefox  Mozilla.Fx  133.0   Tag: firefox winget\n",
        );
        assert_eq!(search[0].name, "Mozilla.Fx");
        assert_eq!(search[0].new_version, None);
        assert_eq!(
            winget.parse(
                OpKind::Search,
                "No package found matching input criteria.\n"
            ),
            []
        );
    }
}
