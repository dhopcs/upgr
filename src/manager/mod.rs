//! The package manager abstraction.
//!
//! A [`Manager`] turns an [`Operation`] into [`CommandSpec`]s and turns the
//! output of query commands back into [`Package`]s. Adding a backend means
//! implementing those two functions in a new module under [`builtin`] and
//! registering it in [`builtin::detect`].

pub(crate) mod builtin;
mod columns;
mod command;
pub(crate) mod custom;
pub(crate) mod git;
mod parse;
pub(crate) mod registry;
pub(crate) mod release;

use std::fmt;

use serde::{Deserialize, Serialize};

pub(crate) use command::{CommandSpec, native_quote, quote};
pub(crate) use registry::Registry;

use crate::{Error, Result};

/// Whether `sh` can run, for the sources whose scripts need it. Always on
/// Unix; on Windows only with one installed, as Git for Windows does.
pub(crate) fn has_posix_shell() -> bool {
    cfg!(unix) || crate::exec::which("sh").is_some()
}

/// The broad family a manager belongs to, used to group managers in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    /// The distribution's own packages.
    System,
    /// Sandboxed desktop applications.
    Apps,
    /// Container images.
    Containers,
    /// Language and developer tooling.
    Dev,
    /// Defined by the user in the config file.
    Custom,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Apps => "Apps",
            Self::Containers => "Containers",
            Self::Dev => "Development",
            Self::Custom => "Custom",
        }
    }
}

/// Identity and description of a manager.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Meta {
    /// Stable identifier used in config and on the command line.
    pub id: String,
    pub name: String,
    /// One-line description aimed at newcomers.
    pub description: String,
    /// Family used for grouping.
    pub category: Category,
}

impl Meta {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        description: impl Into<String>,
        category: Category,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            category,
        }
    }
}

/// The kinds of operation a manager can support, without their arguments.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum OpKind {
    /// Find packages by name or description.
    Search,
    Installed,
    Updates,
    Refresh,
    Upgrade,
    Install,
    Remove,
    Clean,
}

impl OpKind {
    pub const ALL: [Self; 8] = [
        Self::Search,
        Self::Installed,
        Self::Updates,
        Self::Refresh,
        Self::Upgrade,
        Self::Install,
        Self::Remove,
        Self::Clean,
    ];

    /// Kinds whose output is parsed into packages rather than shown to the user.
    pub fn is_query(self) -> bool {
        matches!(self, Self::Search | Self::Installed | Self::Updates)
    }

    /// Lower-case identifier, as used in config files.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Installed => "installed",
            Self::Updates => "updates",
            Self::Refresh => "refresh",
            Self::Upgrade => "upgrade",
            Self::Install => "install",
            Self::Remove => "remove",
            Self::Clean => "clean",
        }
    }

    /// Explanation of what the kind does, including the placeholders it accepts.
    pub fn help(self) -> &'static str {
        match self {
            Self::Search => "Search packages; {query} is replaced by the search term",
            Self::Installed => "List installed packages, one per line",
            Self::Updates => "List available updates, one per line",
            Self::Refresh => "Synchronise package databases",
            Self::Upgrade => "Upgrade everything this source manages",
            Self::Install => "Install packages; {packages} is replaced by the package names",
            Self::Remove => "Remove packages; {packages} is replaced by the package names",
            Self::Clean => "Remove caches and unused dependencies",
        }
    }

    /// A representative operation of this kind, used to probe support.
    fn probe(self) -> Operation {
        let sample = || vec!["sample".to_owned()];
        match self {
            Self::Search => Operation::Search("sample".to_owned()),
            Self::Installed => Operation::Installed,
            Self::Updates => Operation::Updates,
            Self::Refresh => Operation::Refresh,
            Self::Upgrade => Operation::Upgrade,
            Self::Install => Operation::Install(sample()),
            Self::Remove => Operation::Remove(sample()),
            Self::Clean => Operation::Clean,
        }
    }
}

impl fmt::Display for OpKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Something to do with a manager, including its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Search(String),
    Installed,
    Updates,
    Refresh,
    Upgrade,
    Install(Vec<String>),
    Remove(Vec<String>),
    Clean,
}

impl Operation {
    pub fn kind(&self) -> OpKind {
        match self {
            Self::Search(_) => OpKind::Search,
            Self::Installed => OpKind::Installed,
            Self::Updates => OpKind::Updates,
            Self::Refresh => OpKind::Refresh,
            Self::Upgrade => OpKind::Upgrade,
            Self::Install(_) => OpKind::Install,
            Self::Remove(_) => OpKind::Remove,
            Self::Clean => OpKind::Clean,
        }
    }

    /// The package arguments, if this operation takes any.
    pub fn packages(&self) -> &[String] {
        match self {
            Self::Install(packages) | Self::Remove(packages) => packages,
            _ => &[],
        }
    }

    /// Rejects arguments that are empty or could be mistaken for flags.
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Search(query) if query.trim().is_empty() => {
                Err(Error::InvalidInput("the search term is empty".into()))
            }
            Self::Search(query) if query.starts_with('-') => Err(Error::InvalidInput(format!(
                "search term `{query}` looks like a flag"
            ))),
            Self::Install(packages) | Self::Remove(packages) => {
                if packages.is_empty() {
                    return Err(Error::InvalidInput("no packages given".into()));
                }
                match packages.iter().find(|name| !is_valid_package(name)) {
                    Some(bad) => Err(Error::InvalidPackage(bad.clone())),
                    None => Ok(()),
                }
            }
            _ => Ok(()),
        }
    }
}

fn is_valid_package(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// A package as reported by a manager.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    /// Id of the manager that reported it.
    pub manager: String,
    /// Name to pass back to the manager when installing or removing.
    pub name: String,
    /// Installed version, or the available version in search results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The version an update would bring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_version: Option<String>,
    /// Short summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether a search result is already installed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub installed: bool,
}

impl Package {
    /// A package with only a name.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn version(mut self, version: Option<String>) -> Self {
        self.version = version;
        self
    }

    /// Sets the version an update would bring.
    #[must_use]
    pub fn new_version(mut self, version: Option<String>) -> Self {
        self.new_version = version;
        self
    }

    #[must_use]
    pub fn description(mut self, description: Option<String>) -> Self {
        self.description = description;
        self
    }

    #[must_use]
    pub fn installed(mut self, installed: bool) -> Self {
        self.installed = installed;
        self
    }
}

/// Frontend-dependent choices that affect how commands are built.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// Answer yes to every prompt; required when no terminal is attached.
    pub assume_yes: bool,
    /// The privilege escalation program in use, for managers that escalate themselves.
    pub escalator: Option<String>,
}

/// A package manager backend.
pub trait Manager: Send + Sync {
    fn meta(&self) -> &Meta;

    /// Whether the manager's program is installed.
    fn is_available(&self) -> bool;

    /// The commands that perform `op`, or `None` if it is unsupported.
    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>>;

    /// Parses the combined standard output of a query of `kind`.
    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package>;

    /// Whether operations of `kind` are supported.
    fn supports(&self, kind: OpKind) -> bool {
        self.commands(&kind.probe(), &Options::default()).is_some()
    }

    /// All supported kinds, in display order.
    fn capabilities(&self) -> Vec<OpKind> {
        OpKind::ALL
            .into_iter()
            .filter(|kind| self.supports(*kind))
            .collect()
    }

    /// Whether upgrading runs anything as root, and so may ask for a password.
    fn upgrade_needs_root(&self) -> bool {
        self.commands(&Operation::Upgrade, &Options::default())
            .is_some_and(|specs| specs.iter().any(|spec| spec.root))
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::{Manager, Operation, Options};

    /// A custom source's script that prints `message` to stderr and fails,
    /// for the shell custom sources run in: sh, or PowerShell on Windows.
    /// Everything else the tests' scripts do (`echo 'text'`, `sleep`,
    /// `exit`) reads the same in both.
    pub(crate) fn failing_script(message: &str) -> String {
        if cfg!(windows) {
            format!("[Console]::Error.WriteLine('{message}'); exit 1")
        } else {
            format!("echo '{message}' >&2; exit 1")
        }
    }

    /// A file:// address for `path` that curl takes on every system: on
    /// Windows that is `file:///C:/dir/file`.
    pub(crate) fn file_url(path: &std::path::Path) -> String {
        let path = path.to_string_lossy().replace('\\', "/");
        if path.starts_with('/') {
            format!("file://{path}")
        } else {
            format!("file:///{path}")
        }
    }

    /// Renders the commands for `op` as shell-like strings, for assertions.
    pub(crate) fn render(manager: &dyn Manager, op: &Operation, assume_yes: bool) -> Vec<String> {
        let opts = Options {
            assume_yes,
            escalator: None,
        };
        manager
            .commands(op, &opts)
            .unwrap_or_default()
            .iter()
            .map(|spec| {
                let prefix = if spec.root { "# " } else { "" };
                format!("{prefix}{spec}")
            })
            .collect()
    }

    /// Shorthand for an owned package list.
    pub(crate) fn pkgs(names: &[&str]) -> Vec<String> {
        names.iter().map(ToString::to_string).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_package_names() {
        assert!(
            Operation::Install(vec!["firefox".into()])
                .validate()
                .is_ok()
        );
        assert!(Operation::Install(vec![]).validate().is_err());
        for bad in ["--all", "", "a b", "x\n"] {
            assert!(
                matches!(
                    Operation::Remove(vec![bad.into()]).validate(),
                    Err(Error::InvalidPackage(_))
                ),
                "{bad:?} should be rejected"
            );
        }
        assert!(Operation::Search("  ".into()).validate().is_err());
        assert!(Operation::Search("-x".into()).validate().is_err());
        assert!(Operation::Upgrade.validate().is_ok());
    }

    #[test]
    fn kinds_round_trip() {
        for kind in OpKind::ALL {
            assert_eq!(kind.probe().kind(), kind);
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
        assert_eq!(
            OpKind::ALL.iter().filter(|k| k.is_query()).count(),
            3,
            "search, installed and updates are queries"
        );
    }
}
