//! User configuration, stored as TOML.

mod theme;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use theme::{CodeFont, Color, Font, Palette, Preset, TextSize, ThemeConfig};

use crate::automation::{self, Rule};
use crate::exec::Escalation;
use crate::manager::custom::CustomManagerConfig;
use crate::manager::git::{self, GitRepoConfig};
use crate::manager::release::{self, ReleaseConfig};
use crate::{Error, Result};

/// A documented starting point written by `upgr config init`.
pub const TEMPLATE: &str = include_str!("../../assets/config.toml");

/// Everything a user can configure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Behaviour shared by the CLI and GUI.
    pub general: General,
    /// Choosing a source when a package is available from several.
    pub install: Install,
    /// Appearance of the GUI.
    pub ui: ThemeConfig,
    /// Running in the background with a tray icon.
    pub background: Background,
    /// Per-manager switches, keyed by manager id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub managers: BTreeMap<String, ManagerSettings>,
    /// User-defined managers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub custom: Vec<CustomManagerConfig>,
    /// Programs built from git repositories, together the source `git`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub git: Vec<GitRepoConfig>,
    /// Programs downloaded from forge releases, together the source `releases`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub release: Vec<ReleaseConfig>,
    /// Rules run by the background service. Leaving them out of the file means
    /// the default rules; an empty list means none.
    #[serde(rename = "automation", skip_serializing_if = "automation::are_default")]
    pub automations: Vec<Rule>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            general: General::default(),
            install: Install::default(),
            ui: ThemeConfig::default(),
            background: Background::default(),
            managers: BTreeMap::new(),
            custom: Vec::new(),
            git: Vec::new(),
            release: Vec::new(),
            automations: automation::default_rules(),
        }
    }
}

/// Running in the background, which is what makes automations happen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Background {
    /// Keep upgr running after its window closes, and run automations.
    pub enabled: bool,
    /// Start in the background when logging in.
    pub start_at_login: bool,
    /// Show an icon in the system tray while running in the background.
    pub tray: bool,
}

impl Default for Background {
    fn default() -> Self {
        Self {
            enabled: false,
            start_at_login: true,
            tray: true,
        }
    }
}

/// Behaviour shared by the CLI and GUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    /// Answer yes to package manager prompts in the CLI. The GUI always does.
    pub assume_yes: bool,
    /// How privileged commands gain root.
    pub escalation: Escalation,
    /// Look for updates as soon as the GUI opens.
    pub check_on_start: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            assume_yes: false,
            escalation: Escalation::Auto,
            check_on_start: true,
        }
    }
}

/// Choosing a source when `upgr install` finds a package in more than one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Install {
    /// Source ids, best first. Unlisted sources come after every listed one.
    pub prefer: Vec<String>,
    /// Ask which source to use every time, even when `prefer` settles it.
    pub always_ask: bool,
}

impl Install {
    /// Where source `id` stands: lower is better.
    pub fn rank(&self, id: &str) -> usize {
        self.prefer
            .iter()
            .position(|p| p == id)
            .unwrap_or(self.prefer.len())
    }

    /// Whether source `id` is listed in `prefer`.
    pub fn prefers(&self, id: &str) -> bool {
        self.prefer.iter().any(|p| p == id)
    }
}

/// Switches for one manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ManagerSettings {
    /// Whether the manager is used at all.
    pub enabled: bool,
    /// Whether "upgrade everything" includes it.
    pub upgrade: bool,
}

impl Default for ManagerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            upgrade: true,
        }
    }
}

impl Config {
    /// `$XDG_CONFIG_HOME/upgr/config.toml` or its platform equivalent.
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from(".config"))
            .join("upgr")
            .join("config.toml")
    }

    /// Reads and validates the config at `path`; a missing file yields the defaults.
    pub fn load(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(config_error(path, err.to_string())),
        };
        let config: Self =
            toml::from_str(&text).map_err(|err| config_error(path, err.to_string()))?;
        config
            .validate()
            .map_err(|message| config_error(path, message))?;
        Ok(config)
    }

    /// Writes the config to `path` atomically, creating parent directories.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()
            .map_err(|message| config_error(path, message))?;
        let mut tidy = self.clone();
        tidy.managers
            .retain(|_, settings| *settings != ManagerSettings::default());
        for custom in &mut tidy.custom {
            custom
                .commands
                .retain(|_, template| !template.trim().is_empty());
            custom
                .patterns
                .retain(|_, pattern| !pattern.trim().is_empty());
        }
        let text =
            toml::to_string_pretty(&tidy).map_err(|err| config_error(path, err.to_string()))?;
        write_atomic(path, text.as_bytes())
    }

    /// Checks everything that serde cannot: custom managers, git repositories, automations and their ids.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        for custom in &self.custom {
            custom.validate()?;
            if !seen.insert(custom.id.as_str()) {
                return Err(format!("custom manager `{}` is defined twice", custom.id));
            }
        }
        git::validate_all(&self.git)?;
        if !self.git.is_empty() && seen.contains(git::ID) {
            return Err(format!(
                "the custom manager id `{}` is taken by your git repositories; choose another",
                git::ID
            ));
        }
        release::validate_all(&self.release)?;
        if !self.release.is_empty() && seen.contains(release::ID) {
            return Err(format!(
                "the custom manager id `{}` is taken by your releases; choose another",
                release::ID
            ));
        }
        automation::validate(&self.automations)
    }

    /// The switches for manager `id`.
    pub fn settings(&self, id: &str) -> ManagerSettings {
        self.managers.get(id).copied().unwrap_or_default()
    }

    /// Mutable switches for manager `id`, created on first use.
    pub fn settings_mut(&mut self, id: &str) -> &mut ManagerSettings {
        self.managers.entry(id.to_owned()).or_default()
    }
}

/// Whether `id` is usable as a source or automation id: lowercase letters, digits, `-` and `_`.
pub(crate) fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// `base`, or `base-2`, `base-3`… whichever is the first not `taken`.
pub(crate) fn unique_id(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_owned();
    }
    let mut n = 2;
    loop {
        let id = format!("{base}-{n}");
        if !taken(&id) {
            return id;
        }
        n += 1;
    }
}

fn config_error(path: &Path, message: String) -> Error {
    Error::Config {
        path: path.to_owned(),
        message,
    }
}

/// Writes `bytes` to a sibling temp file and renames it over `path`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut file = fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::OpKind;

    #[test]
    fn unique_ids_skip_taken() {
        let taken = ["brew", "brew-2"];
        assert_eq!(unique_id("brew", |id| taken.contains(&id)), "brew-3");
        assert_eq!(unique_id("new", |id| taken.contains(&id)), "new");
    }

    #[test]
    fn template_matches_defaults() {
        let parsed: Config = toml::from_str(TEMPLATE).unwrap();
        assert_eq!(parsed, Config::default());
    }

    #[test]
    fn round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/config.toml");
        let mut config = Config::default();
        config.general.escalation = Escalation::Doas;
        config.ui.preset = Preset::Forest;
        config.ui.colors.accent = Some(Color::hex(0x123456));
        config.settings_mut("snap").enabled = false;
        config.settings_mut("pacman");
        config.custom.push(CustomManagerConfig::example());
        config.git.push(GitRepoConfig::example());
        config.release.push(ReleaseConfig::example());
        config.save(&path).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("[managers.pacman]"),
            "defaults are pruned:\n{text}"
        );
        assert!(text.contains("[[custom]]"), "{text}");

        let loaded = Config::load(&path).unwrap();
        assert!(!loaded.settings("snap").enabled);
        assert_eq!(loaded.ui.colors.accent, Some(Color::hex(0x123456)));
        assert_eq!(loaded.custom, config.custom);
        assert_eq!(loaded.git, config.git);
        assert_eq!(loaded.release, config.release);
        assert!(text.contains("[[release]]"), "{text}");
        assert!(text.contains("[[git]]"), "{text}");
    }

    #[test]
    fn automations_default_until_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut config = Config::default();
        config.background.enabled = true;
        config.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("[[automation]]"),
            "defaults are pruned:\n{text}"
        );
        assert_eq!(Config::load(&path).unwrap(), config);

        config.automations[1].enabled = true;
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);

        config.automations.clear();
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap().automations, []);

        config.automations = vec![automation::default_rules().remove(0); 2];
        assert!(config.save(&path).is_err(), "duplicate ids are rejected");
    }

    #[test]
    fn missing_file_is_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Config::load(&dir.path().join("none.toml")).ok(),
            Some(Config::default())
        );
    }

    #[test]
    fn parses_hand_written_config() {
        let config: Config = toml::from_str(
            r#"
            [general]
            escalation = "run0"

            [install]
            prefer = ["flatpak", "pacman"]

            [managers.docker]
            upgrade = false

            [[custom]]
            id = "npm"
            name = "npm (global)"
            requires = "npm"
            root = true

            [custom.commands]
            installed = "npm ls -g --depth=0 --parseable"
            upgrade = "npm update -g"
            "#,
        )
        .unwrap();
        assert!(config.settings("docker").enabled);
        assert!(!config.settings("docker").upgrade);
        assert_eq!(config.install.rank("pacman"), 1);
        assert_eq!(config.install.rank("snap"), 2);
        assert!(config.install.prefers("flatpak") && !config.install.prefers("snap"));
        assert_eq!(
            config.custom[0].template(OpKind::Upgrade),
            Some("npm update -g")
        );
        assert!(config.validate().is_ok());
    }

    #[test]
    fn rejects_typos_and_duplicates() {
        let err = toml::from_str::<Config>("[general]\nasume_yes = true\n").unwrap_err();
        assert!(err.to_string().contains("asume_yes"), "{err}");
        let err = toml::from_str::<Config>(
            "[[custom]]\nid = \"x\"\n[custom.commands]\nfrobnicate = \"x\"\n",
        )
        .unwrap_err();
        assert!(err.to_string().contains("frobnicate"), "{err}");

        let duplicate = Config {
            custom: vec![
                CustomManagerConfig::example(),
                CustomManagerConfig::example(),
            ],
            ..Config::default()
        };
        assert!(duplicate.validate().is_err());
    }

    #[test]
    fn parses_releases() {
        let config: Config = toml::from_str(
            r#"
            [[release]]
            name = "ripgrep"
            repo = "BurntSushi/ripgrep"
            bin = ["rg"]

            [[release]]
            name = "tool"
            repo = "https://git.example.com/me/tool"
            forge = "gitea"
            asset = "*linux-amd64.tar.gz"
            "#,
        )
        .unwrap();
        assert_eq!(config.release.len(), 2);
        assert!(config.validate().is_ok());
        assert!(
            toml::from_str::<Config>("[[release]]\nname = \"x\"\nbins = [\"x\"]\n").is_err(),
            "typos are caught"
        );
    }

    #[test]
    fn parses_git_repositories() {
        let config: Config = toml::from_str(
            r#"
            [[git]]
            name = "neovim"
            url = "https://github.com/neovim/neovim.git"
            tags = "v*"
            build = "make CMAKE_BUILD_TYPE=Release"
            install = "make install"
            root = true

            [[git]]
            name = "mytool"
            dir = "~/src/mytool"
            install = "cargo install --locked --path ."
            "#,
        )
        .unwrap();
        assert_eq!(config.git.len(), 2);
        assert!(config.validate().is_ok());
        assert!(
            toml::from_str::<Config>("[[git]]\nname = \"x\"\nbuidl = \"make\"\n").is_err(),
            "typos are caught"
        );

        let clash = Config {
            custom: vec![CustomManagerConfig {
                id: git::ID.into(),
                ..CustomManagerConfig::default()
            }],
            ..config
        };
        assert!(clash.validate().is_err());
    }

    #[test]
    fn invalid_file_reports_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[ui]\nscale = \"big\"\n").unwrap();
        let err = Config::load(&path).unwrap_err();
        assert!(err.to_string().contains("config.toml"), "{err}");
    }
}
