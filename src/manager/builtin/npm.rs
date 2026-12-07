//! Global Node.js packages installed with npm.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// Command-line tools from the npm registry, installed with `npm -g`.
pub(crate) struct Npm {
    meta: Meta,
    available: bool,
    root: bool,
}

impl Npm {
    pub(crate) fn detect() -> Self {
        let npm = which("npm");
        let root = npm
            .as_deref()
            .is_some_and(|npm| needs_root(&global_prefix(npm)));
        Self::new(npm.is_some(), root)
    }

    /// `root` is whether the global prefix belongs to another user, as with a
    /// distribution's Node.js, rather than to a version manager such as nvm.
    pub(crate) fn new(available: bool, root: bool) -> Self {
        Self {
            meta: Meta::new(
                "npm",
                "npm",
                "Command-line tools written in JavaScript, from npm",
                Category::Dev,
            ),
            available,
            root,
        }
    }
}

/// Where global packages go: the configured prefix, or else where npm itself lives.
fn global_prefix(npm: &Path) -> PathBuf {
    let from_env = ["NPM_CONFIG_PREFIX", "npm_config_prefix"]
        .into_iter()
        .find_map(env::var_os)
        .map(PathBuf::from);
    let from_npmrc = || {
        let home = dirs::home_dir()?;
        let npmrc = fs::read_to_string(home.join(".npmrc")).ok()?;
        prefix_from_npmrc(&npmrc, &home)
    };
    from_env
        .or_else(from_npmrc)
        .unwrap_or_else(|| npm.parent().unwrap_or(npm).to_path_buf())
}

/// The `prefix` setting of an `.npmrc`, with `~` and `${HOME}` expanded.
fn prefix_from_npmrc(npmrc: &str, home: &Path) -> Option<PathBuf> {
    let value = npmrc.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "prefix").then(|| value.trim().trim_matches('"'))
    })?;
    let home = home.to_string_lossy();
    let value = value.replace("${HOME}", &home);
    Some(match value.strip_prefix("~/") {
        Some(rest) => Path::new(home.as_ref()).join(rest),
        None => PathBuf::from(value),
    })
}

/// Whether `path`, or its nearest existing ancestor, belongs to another user.
#[cfg(unix)]
fn needs_root(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let me = rustix::process::geteuid().as_raw();
    path.ancestors()
        .find_map(|dir| fs::metadata(dir).ok())
        .is_some_and(|meta| meta.uid() != me)
}

/// On Windows the global prefix is in the user's own `%AppData%`.
#[cfg(not(unix))]
fn needs_root(_path: &Path) -> bool {
    false
}

impl Manager for Npm {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let npm = |args: &[&str]| CommandSpec::new("npm").args(args.iter().copied());
        let change = |args: &[&str]| {
            let spec = npm(args).arg("--global");
            if self.root { spec.root() } else { spec }
        };
        let spec = match op {
            Operation::Search(query) => npm(&["search", "--parseable", query]),
            Operation::Installed => npm(&["ls", "--global", "--depth=0", "--json"]),
            // Exits with 1 whenever something is outdated.
            Operation::Updates => npm(&["outdated", "--global", "--json"]).ok_codes(&[0, 1]),
            Operation::Upgrade => change(&["update"]),
            Operation::Install(packages) => change(&["install"]).args(packages),
            Operation::Remove(packages) => change(&["uninstall"]).args(packages),
            Operation::Refresh | Operation::Clean => return None,
        };
        Some(vec![spec])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        let string = |value: &Value, key: &str| value.get(key)?.as_str().and_then(parse::text);
        match kind {
            // name, description, date, version, keywords
            OpKind::Search => parse::tab_rows(stdout)
                .map(|cols| {
                    let column = |i: usize| cols.get(i).and_then(|value| parse::text(value));
                    Package::named(cols[0].trim())
                        .description(column(1))
                        .version(column(3))
                })
                .collect(),
            OpKind::Installed => json_entries(stdout, Some("dependencies"))
                .into_iter()
                .map(|(name, info)| Package::named(name).version(string(&info, "version")))
                .collect(),
            OpKind::Updates => json_entries(stdout, None)
                .into_iter()
                .map(|(name, info)| {
                    Package::named(name)
                        .version(string(&info, "current"))
                        .new_version(string(&info, "wanted").or_else(|| string(&info, "latest")))
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// The object members of a JSON object, or of its `field` member.
fn json_entries(stdout: &str, field: Option<&str>) -> Vec<(String, Value)> {
    let mut value: Value = serde_json::from_str(stdout).unwrap_or_default();
    if let Some(field) = field {
        value = value.get_mut(field).map(Value::take).unwrap_or_default();
    }
    match value {
        Value::Object(map) => map
            .into_iter()
            .filter(|(_, info)| info.is_object())
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn escalates_only_for_a_foreign_prefix() {
        assert_eq!(
            render(&Npm::new(true, true), &Operation::Upgrade, false),
            ["# npm update --global"]
        );
        assert_eq!(
            render(
                &Npm::new(true, false),
                &Operation::Install(pkgs(&["@bitwarden/cli"])),
                false
            ),
            ["npm install --global @bitwarden/cli"]
        );
        assert_eq!(
            render(&Npm::new(true, true), &Operation::Updates, false),
            ["npm outdated --global --json"]
        );
        let mine = tempfile::tempdir().unwrap();
        assert!(!needs_root(&mine.path().join("not/created/yet")));
        assert_eq!(
            needs_root(Path::new("/")),
            cfg!(unix) && !crate::exec::is_root()
        );
    }

    #[test]
    fn reads_npmrc_prefix() {
        let home = Path::new("/home/me");
        assert_eq!(
            prefix_from_npmrc("fund=false\nprefix = ~/.npm-global\n", home),
            Some(PathBuf::from("/home/me/.npm-global"))
        );
        assert_eq!(
            prefix_from_npmrc("prefix=${HOME}/.local", home),
            Some(PathBuf::from("/home/me/.local"))
        );
        assert_eq!(prefix_from_npmrc("registry=https://x\n", home), None);
    }

    #[test]
    fn parses_outputs() {
        let npm = Npm::new(true, false);
        let installed = npm.parse(
            OpKind::Installed,
            r#"{"name":"lib","dependencies":{"@bitwarden/cli":{"version":"2026.2.0","overridden":false},"npm":{"version":"12.2.3"}}}"#,
        );
        assert_eq!(installed.len(), 2);
        assert_eq!(installed[0].name, "@bitwarden/cli");
        assert_eq!(installed[0].version.as_deref(), Some("2026.2.0"));

        let updates = npm.parse(
            OpKind::Updates,
            r#"{"@bitwarden/cli":{"current":"2026.2.0","wanted":"2026.11.1","latest":"2026.11.1","dependent":"global","location":"/usr/lib/node_modules/@bitwarden/cli"}}"#,
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].version.as_deref(), Some("2026.2.0"));
        assert_eq!(updates[0].new_version.as_deref(), Some("2026.11.1"));
        assert_eq!(npm.parse(OpKind::Updates, ""), []);
        assert_eq!(npm.parse(OpKind::Updates, "{}"), []);

        let search = npm.parse(
            OpKind::Search,
            "@vscode/ripgrep\tA module for using ripgrep in a Node project\t2026-05-07\t1.18.0\t\n",
        );
        assert_eq!(search[0].name, "@vscode/ripgrep");
        assert_eq!(search[0].version.as_deref(), Some("1.18.0"));
        assert_eq!(
            search[0].description.as_deref(),
            Some("A module for using ripgrep in a Node project")
        );
    }
}
