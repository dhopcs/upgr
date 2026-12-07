//! Managers defined in the config file as shell command templates.
//!
//! Each operation maps to a shell snippet, run with `sh -c`, or on Windows
//! with PowerShell. `{query}` and `{packages}` are replaced by arguments
//! quoted for that shell. Query output is parsed
//! line by line with a regex whose named groups `name`, `version`,
//! `new_version` and `description` fill in the package; lines that do not
//! match are ignored.

use std::collections::BTreeMap;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, native_quote, parse,
};
use crate::exec::which;

/// Parse pattern used when a query has no pattern configured.
pub(crate) fn default_pattern(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Search => r"^(?P<name>\S+)(?:\s+(?P<description>.+))?",
        OpKind::Updates => {
            r"^(?P<name>\S+)(?:\s+(?P<version>\S+)(?:\s+(?:->\s+)?(?P<new_version>\S+))?)?"
        }
        _ => r"^(?P<name>\S+)(?:\s+(?P<version>\S+))?",
    }
}

/// The definition of a custom manager, exactly as stored in the config file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CustomManagerConfig {
    /// Identifier used on the command line; reusing a built-in id replaces it.
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Program that must be on `PATH` for the manager to be offered.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub requires: String,
    /// Run every non-query command with privilege escalation.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
    /// Shell templates, keyed by operation.
    pub commands: BTreeMap<OpKind, String>,
    /// Regexes for parsing query output, keyed by operation.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub patterns: BTreeMap<OpKind, String>,
}

impl CustomManagerConfig {
    /// A ready-made example for Ruby gems, which have no built-in source.
    pub fn example() -> Self {
        let commands = [
            (OpKind::Search, "gem search {query}"),
            (OpKind::Installed, "gem list"),
            (OpKind::Updates, "gem outdated"),
            (OpKind::Upgrade, "gem update"),
            (OpKind::Install, "gem install {packages}"),
            (OpKind::Remove, "gem uninstall {packages}"),
            (OpKind::Clean, "gem cleanup"),
        ];
        let patterns = [
            (OpKind::Search, r"^(?P<name>\S+) \((?P<version>[^)]+)\)"),
            (
                OpKind::Installed,
                r"^(?P<name>\S+) \((?:default: )?(?P<version>[^,)]+)",
            ),
            (
                OpKind::Updates,
                r"^(?P<name>\S+) \((?P<version>\S+) < (?P<new_version>[^)]+)\)",
            ),
        ];
        let owned =
            |pairs: &[(OpKind, &str)]| pairs.iter().map(|(k, v)| (*k, (*v).to_owned())).collect();
        Self {
            id: "gem".into(),
            name: "RubyGems".into(),
            description: "Ruby libraries and command-line tools".into(),
            requires: "gem".into(),
            root: false,
            commands: owned(&commands),
            patterns: owned(&patterns),
        }
    }

    /// Checks the definition and compiles its patterns.
    pub fn validate(&self) -> Result<BTreeMap<OpKind, Regex>, String> {
        if !crate::config::is_valid_id(&self.id) {
            return Err(format!(
                "custom manager id `{}` must be non-empty lowercase letters, digits, `-` or `_`",
                self.id
            ));
        }
        if let Some(kind) = self.patterns.keys().find(|kind| !kind.is_query()) {
            return Err(format!(
                "{}: patterns only apply to search, installed and updates, not `{kind}`",
                self.id
            ));
        }
        OpKind::ALL
            .into_iter()
            .filter(|kind| kind.is_query())
            .map(|kind| {
                let source = self
                    .patterns
                    .get(&kind)
                    .map(String::as_str)
                    .filter(|p| !p.trim().is_empty())
                    .unwrap_or_else(|| default_pattern(kind));
                let regex = Regex::new(source)
                    .map_err(|err| format!("{}: invalid {kind} pattern: {err}", self.id))?;
                if !regex.capture_names().any(|name| name == Some("name")) {
                    return Err(format!(
                        "{}: the {kind} pattern needs a `name` group",
                        self.id
                    ));
                }
                Ok((kind, regex))
            })
            .collect()
    }

    /// The template for `kind`, if one is configured.
    pub fn template(&self, kind: OpKind) -> Option<&str> {
        self.commands
            .get(&kind)
            .map(String::as_str)
            .filter(|t| !t.trim().is_empty())
    }
}

/// A [`Manager`] built from a [`CustomManagerConfig`].
pub(crate) struct CustomManager {
    meta: Meta,
    config: CustomManagerConfig,
    patterns: BTreeMap<OpKind, Regex>,
    available: bool,
}

impl CustomManager {
    /// Validates `config` and builds the manager.
    pub(crate) fn new(mut config: CustomManagerConfig) -> Result<Self, String> {
        let patterns = config.validate()?;
        for text in [
            &mut config.name,
            &mut config.description,
            &mut config.requires,
        ]
        .into_iter()
        .chain(config.commands.values_mut())
        {
            *text = text.trim().to_owned();
        }
        let name = if config.name.is_empty() {
            config.id.clone()
        } else {
            config.name.clone()
        };
        let available = config.requires.is_empty() || which(&config.requires).is_some();
        Ok(Self {
            meta: Meta::new(
                config.id.clone(),
                name,
                config.description.clone(),
                Category::Custom,
            ),
            config,
            patterns,
            available,
        })
    }
}

impl Manager for CustomManager {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, _opts: &Options) -> Option<Vec<CommandSpec>> {
        let template = self.config.template(op.kind())?;
        let spec = CommandSpec::native_shell(render(template, op));
        let root = self.config.root && !op.kind().is_query();
        Some(vec![if root { spec.root() } else { spec }])
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        let Some(pattern) = self.patterns.get(&kind) else {
            return Vec::new();
        };
        parse::lines(stdout)
            .filter_map(|line| pattern.captures(line))
            .filter_map(|caps| {
                let group = |name: &str| caps.name(name).and_then(|m| parse::text(m.as_str()));
                Some(
                    Package::named(group("name")?)
                        .version(group("version"))
                        .new_version(group("new_version"))
                        .description(group("description")),
                )
            })
            .collect()
    }
}

/// Substitutes `{query}` and `{packages}` in `template` with shell-quoted values.
pub(crate) fn render(template: &str, op: &Operation) -> String {
    let query = match op {
        Operation::Search(query) => native_quote(query).into_owned(),
        _ => String::new(),
    };
    let packages = op
        .packages()
        .iter()
        .map(|p| native_quote(p).into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    template
        .replace("{query}", &query)
        .replace("{packages}", &packages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render as render_ops};

    fn manager(commands: &[(OpKind, &str)], patterns: &[(OpKind, &str)]) -> CustomManager {
        CustomManager::new(CustomManagerConfig {
            id: "test".into(),
            name: "Test".into(),
            root: true,
            commands: commands
                .iter()
                .map(|(k, v)| (*k, (*v).to_owned()))
                .collect(),
            patterns: patterns
                .iter()
                .map(|(k, v)| (*k, (*v).to_owned()))
                .collect(),
            ..CustomManagerConfig::default()
        })
        .unwrap()
    }

    /// How a script shows in a plan on this system.
    fn shell(script: &str) -> String {
        CommandSpec::native_shell(script).to_string()
    }

    #[test]
    fn substitutes_quoted_arguments() {
        let op = Operation::Install(pkgs(&["a", "it's"]));
        assert_eq!(
            render("tool add {packages} --yes", &op),
            if cfg!(windows) {
                "tool add a 'it''s' --yes"
            } else {
                r"tool add a 'it'\''s' --yes"
            }
        );
        assert_eq!(
            render(
                "tool find {query}",
                &Operation::Search("x; rm -rf ~".into())
            ),
            "tool find 'x; rm -rf ~'"
        );
    }

    #[test]
    fn only_configured_operations_are_supported() {
        let m = manager(&[(OpKind::Upgrade, "tool up"), (OpKind::Search, "  ")], &[]);
        assert_eq!(m.capabilities(), [OpKind::Upgrade]);
        assert_eq!(
            render_ops(&m, &Operation::Upgrade, false),
            [format!("# {}", shell("tool up"))]
        );
    }

    #[test]
    fn queries_never_escalate() {
        let m = manager(&[(OpKind::Installed, "tool ls")], &[]);
        assert_eq!(
            render_ops(&m, &Operation::Installed, false),
            [shell("tool ls")]
        );
    }

    #[test]
    fn default_patterns_parse_common_formats() {
        let m = manager(&[], &[]);
        let installed = m.parse(OpKind::Installed, "foo 1.0\nbar\n");
        assert_eq!(installed[0].version.as_deref(), Some("1.0"));
        assert_eq!(installed[1].name, "bar");
        let updates = m.parse(OpKind::Updates, "foo 1.0 -> 2.0\nbar 1 2\n");
        assert_eq!(updates[0].new_version.as_deref(), Some("2.0"));
        assert_eq!(updates[1].new_version.as_deref(), Some("2"));
        let search = m.parse(OpKind::Search, "foo  A thing that does stuff\n");
        assert_eq!(
            search[0].description.as_deref(),
            Some("A thing that does stuff")
        );
    }

    #[test]
    fn custom_patterns() {
        let example = CustomManager::new(CustomManagerConfig::example()).unwrap();
        let updates = example.parse(OpKind::Updates, "bigdecimal (3.3.1 < 4.1.3)\n");
        assert_eq!(updates[0].name, "bigdecimal");
        assert_eq!(updates[0].version.as_deref(), Some("3.3.1"));
        assert_eq!(updates[0].new_version.as_deref(), Some("4.1.3"));
        let installed = example.parse(
            OpKind::Installed,
            "abbrev (default: 0.1.2)\nbundler (default: 4.0.3, 2.7.1)\nrake (13.4.2)\n",
        );
        assert_eq!(installed.len(), 3);
        assert_eq!(installed[1].version.as_deref(), Some("4.0.3"));
        let search = example.parse(OpKind::Search, "rake (13.4.2)\n");
        assert_eq!(search[0].version.as_deref(), Some("13.4.2"));
    }

    #[test]
    fn rejects_bad_definitions() {
        let base = CustomManagerConfig {
            id: "ok".into(),
            ..CustomManagerConfig::default()
        };
        let cases = [
            CustomManagerConfig {
                id: "Bad Id".into(),
                ..base.clone()
            },
            CustomManagerConfig {
                patterns: BTreeMap::from([(OpKind::Search, "(".into())]),
                ..base.clone()
            },
            CustomManagerConfig {
                patterns: BTreeMap::from([(OpKind::Search, r"^(\S+)".into())]),
                ..base.clone()
            },
            CustomManagerConfig {
                patterns: BTreeMap::from([(OpKind::Upgrade, r"(?P<name>.*)".into())]),
                ..base.clone()
            },
        ];
        for case in cases {
            assert!(case.validate().is_err(), "{case:?} should be invalid");
        }
        assert!(base.validate().is_ok());
    }

    #[test]
    fn missing_requirement_is_unavailable() {
        let m = CustomManager::new(CustomManagerConfig {
            id: "x".into(),
            requires: "definitely-not-a-real-program-42".into(),
            ..CustomManagerConfig::default()
        })
        .unwrap();
        assert!(!m.is_available());
        assert_eq!(m.meta().name, "x");
    }
}
