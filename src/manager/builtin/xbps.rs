//! Void Linux packages via XBPS.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// Packages via `xbps-install`, `xbps-remove` and `xbps-query`.
pub(crate) struct Xbps {
    meta: Meta,
    available: bool,
}

impl Xbps {
    pub(crate) fn detect() -> Self {
        Self::new(which("xbps-install").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "xbps",
                "XBPS",
                "Void Linux system packages",
                Category::System,
            ),
            available,
        }
    }
}

/// Splits `name-1.2.3_1` into its name and `1.2.3_1`.
fn split_pkgver(pkgver: &str) -> (&str, Option<String>) {
    match pkgver.rsplit_once('-') {
        Some((name, version)) if !name.is_empty() && version.contains('_') => {
            (name, Some(version.to_owned()))
        }
        _ => (pkgver, None),
    }
}

impl Manager for Xbps {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let change = |program: &str, args: &[&str]| {
            CommandSpec::new(program)
                .args(args.iter().copied())
                .arg_if(opts.assume_yes, "-y")
                .root()
        };
        let spec = match op {
            Operation::Search(query) => CommandSpec::new("xbps-query").args(["-Rs", query]),
            Operation::Installed => CommandSpec::new("xbps-query").arg("-l"),
            // -M syncs into memory, so listing updates needs no root; -n is a dry run.
            Operation::Updates => CommandSpec::new("xbps-install").arg("-Mun"),
            Operation::Refresh => CommandSpec::new("xbps-install").arg("-S").root(),
            Operation::Upgrade => change("xbps-install", &["-Su"]),
            Operation::Install(packages) => change("xbps-install", &["-S"]).args(packages),
            Operation::Remove(packages) => change("xbps-remove", &["-R"]).args(packages),
            Operation::Clean => change("xbps-remove", &["-Oo"]),
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        parse::lines(stdout)
            .filter_map(|line| {
                let mut words = line.split_whitespace();
                let first = words.next()?;
                let package = |pkgver: &str| {
                    let (name, version) = split_pkgver(pkgver);
                    (Package::named(name), version)
                };
                match kind {
                    // `[*] name-1.0_1   Description`, where `*` marks installed packages.
                    OpKind::Search => {
                        let (pkg, version) = package(words.next()?);
                        let rest = words.collect::<Vec<_>>().join(" ");
                        Some(
                            pkg.version(version)
                                .description(parse::text(&rest))
                                .installed(first == "[*]"),
                        )
                    }
                    // `ii name-1.0_1   Description`
                    OpKind::Installed => {
                        let (pkg, version) = package(words.next()?);
                        Some(pkg.version(version))
                    }
                    // `name-1.1_1 update x86_64 <repository> <sizes>`
                    OpKind::Updates => {
                        // New dependencies show up as `install`; they are not updates.
                        (words.next()? == "update").then(|| {
                            let (pkg, version) = package(first);
                            pkg.new_version(version)
                        })
                    }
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
        let xbps = Xbps::new(true);
        assert_eq!(
            render(&xbps, &Operation::Upgrade, true),
            ["# xbps-install -Su -y"]
        );
        assert_eq!(
            render(&xbps, &Operation::Install(pkgs(&["ripgrep"])), false),
            ["# xbps-install -S ripgrep"]
        );
        assert_eq!(
            render(&xbps, &Operation::Updates, false),
            ["xbps-install -Mun"]
        );
        assert_eq!(
            render(&xbps, &Operation::Clean, true),
            ["# xbps-remove -Oo -y"]
        );
    }

    #[test]
    fn splits_package_versions() {
        assert_eq!(
            split_pkgver("ripgrep-14.1.1_1"),
            ("ripgrep", Some("14.1.1_1".into()))
        );
        assert_eq!(
            split_pkgver("python3-pip-24.0_1"),
            ("python3-pip", Some("24.0_1".into()))
        );
        assert_eq!(split_pkgver("base-system"), ("base-system", None));
    }

    #[test]
    fn parses_outputs() {
        let xbps = Xbps::new(true);
        let search = xbps.parse(
            OpKind::Search,
            "[*] ripgrep-14.1.1_1           Fast line-oriented regex search tool\n[-] ripgrep-all-0.10.6_1       Ripgrep, but also search in PDFs\n",
        );
        assert_eq!(search.len(), 2);
        assert!(search[0].installed);
        assert_eq!(search[1].name, "ripgrep-all");
        assert_eq!(
            search[1].description.as_deref(),
            Some("Ripgrep, but also search in PDFs")
        );

        let installed = xbps.parse(
            OpKind::Installed,
            "ii base-files-0.143_3            Void Linux base system files\n",
        );
        assert_eq!(installed[0].name, "base-files");
        assert_eq!(installed[0].version.as_deref(), Some("0.143_3"));

        let updates = xbps.parse(
            OpKind::Updates,
            "linux6.12-6.12.9_1 update x86_64 https://repo-default.voidlinux.org/current 151519232 121520128\nlinux-firmware-20241210_1 install noarch https://repo-default.voidlinux.org/current 1 2\nxbps-0.60.4_1 remove x86_64 - 0 0\n",
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].name, "linux6.12");
        assert_eq!(updates[0].new_version.as_deref(), Some("6.12.9_1"));
    }
}
