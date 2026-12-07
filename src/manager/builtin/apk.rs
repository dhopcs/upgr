//! Alpine Linux packages via apk.

use std::sync::LazyLock;

use regex::Regex;

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

static UPGRADABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+) .*\[upgradable from: ([^\]\s]+)\]").expect("valid regex"));

/// `.apk` packages via `apk`. It never prompts unless asked to with `-i`.
pub(crate) struct Apk {
    meta: Meta,
    available: bool,
}

impl Apk {
    pub(crate) fn detect() -> Self {
        Self::new(which("apk").is_some())
    }

    pub(crate) fn new(available: bool) -> Self {
        Self {
            meta: Meta::new(
                "apk",
                "apk",
                "Alpine Linux system packages",
                Category::System,
            ),
            available,
        }
    }
}

/// Splits `name-1.2.3-r0` into its name and `1.2.3-r0`.
fn split_pkgver(pkgver: &str) -> (&str, Option<String>) {
    let mut parts = pkgver.rsplitn(3, '-');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(release), Some(version), Some(name))
            if release.starts_with('r') && version.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            (name, Some(format!("{version}-{release}")))
        }
        _ => (pkgver, None),
    }
}

impl Manager for Apk {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let apk = |args: &[&str]| CommandSpec::new("apk").args(args.iter().copied());
        let spec = match op {
            Operation::Search(query) => apk(&["search", "-v", query]),
            Operation::Installed => apk(&["list", "--installed"]),
            Operation::Updates => apk(&["list", "--upgradable"]),
            Operation::Refresh => apk(&["update"]).root(),
            Operation::Upgrade => apk(&["upgrade", "--update-cache"]).root(),
            Operation::Install(packages) => apk(&["add"]).args(packages).root(),
            Operation::Remove(packages) => apk(&["del"]).args(packages).root(),
            // `apk cache clean` fails unless a local cache was configured.
            Operation::Clean => return None,
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        match kind {
            OpKind::Search => parse::lines(stdout)
                .map(|line| {
                    let (pkgver, description) = line.split_once(" - ").unwrap_or((line, ""));
                    let (name, version) = split_pkgver(pkgver.trim());
                    Package::named(name)
                        .version(version)
                        .description(parse::text(description))
                })
                .collect(),
            OpKind::Installed => parse::lines(stdout)
                .filter_map(|line| line.split_whitespace().next())
                .map(|pkgver| {
                    let (name, version) = split_pkgver(pkgver);
                    Package::named(name).version(version)
                })
                .collect(),
            OpKind::Updates => parse::lines(stdout)
                .filter_map(|line| UPGRADABLE.captures(line))
                .map(|caps| {
                    let (name, new_version) = split_pkgver(&caps[1]);
                    let (_, version) = split_pkgver(&caps[2]);
                    Package::named(name)
                        .version(version)
                        .new_version(new_version)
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
    fn builds_commands() {
        let apk = Apk::new(true);
        assert_eq!(
            render(&apk, &Operation::Upgrade, true),
            ["# apk upgrade --update-cache"]
        );
        assert_eq!(
            render(&apk, &Operation::Remove(pkgs(&["vim", "git"])), false),
            ["# apk del vim git"]
        );
        assert!(!apk.supports(OpKind::Clean));
    }

    #[test]
    fn splits_package_versions() {
        assert_eq!(
            split_pkgver("ripgrep-14.1.1-r0"),
            ("ripgrep", Some("14.1.1-r0".into()))
        );
        assert_eq!(
            split_pkgver("py3-setuptools-70.3.0-r0"),
            ("py3-setuptools", Some("70.3.0-r0".into()))
        );
        assert_eq!(
            split_pkgver("gtk+3.0-3.24.43-r0"),
            ("gtk+3.0", Some("3.24.43-r0".into()))
        );
        assert_eq!(split_pkgver("lonely"), ("lonely", None));
        assert_eq!(split_pkgver("font-noto-cjk"), ("font-noto-cjk", None));
    }

    #[test]
    fn parses_outputs() {
        let apk = Apk::new(true);
        let search = apk.parse(
            OpKind::Search,
            "ripgrep-14.1.1-r0 - ripgrep combines the usability of The Silver Searcher with the raw speed of grep\nripgrep-doc-14.1.1-r0 - ripgrep (documentation)\n",
        );
        assert_eq!(search.len(), 2);
        assert_eq!(search[1].name, "ripgrep-doc");
        assert_eq!(
            search[1].description.as_deref(),
            Some("ripgrep (documentation)")
        );

        let installed = apk.parse(
            OpKind::Installed,
            "musl-1.2.5-r9 x86_64 {musl} (MIT) [installed]\nbusybox-1.37.0-r12 x86_64 {busybox} (GPL-2.0-only) [installed]\n",
        );
        assert_eq!(installed[1].name, "busybox");
        assert_eq!(installed[1].version.as_deref(), Some("1.37.0-r12"));

        let updates = apk.parse(
            OpKind::Updates,
            "busybox-1.37.0-r13 x86_64 {busybox} (GPL-2.0-only) [upgradable from: busybox-1.37.0-r12]\n",
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].name, "busybox");
        assert_eq!(updates[0].version.as_deref(), Some("1.37.0-r12"));
        assert_eq!(updates[0].new_version.as_deref(), Some("1.37.0-r13"));
    }
}
