//! Programs downloaded from the releases of GitHub, GitLab, Forgejo or Gitea.
//!
//! Every `[[release]]` entry in the config is one program, and together they
//! make up one source with the id [`ID`]. Checking for updates asks the forge
//! for the latest release and compares its tag with the one recorded when the
//! program was installed, in [`state_root`]`/<name>`. That file also lists the
//! files upgr put in place, so removing undoes exactly that and nothing more.
//!
//! Installing downloads the release asset that fits this computer (or the one
//! matching `asset`), checks it against a published SHA-256 checksum when the
//! release has one, unpacks it and copies the programs named in `bin` into
//! `bin_dir`. For anything else, such as a `.deb` or fonts, the entry's own
//! `install` step runs instead.
//!
//! Like every manager, this only *describes* work: each operation is a POSIX
//! shell script, shown in full before it runs. It needs `curl`, and `tar` or
//! `unzip` for archives.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Component, PathBuf};

use serde::{Deserialize, Serialize};

use super::git::{PRELUDE, expand_home, home, is_valid_name, parallel, shell};
use super::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse, quote,
};
use crate::exec::which;

/// The id of the source made of every configured release.
pub(crate) const ID: &str = "releases";

/// The software a project's forge runs, which decides how its releases are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Forge {
    /// github.com, or GitHub Enterprise.
    Github,
    /// gitlab.com, or a GitLab of its own.
    Gitlab,
    /// Forgejo or Gitea, such as Codeberg.
    #[serde(alias = "gitea", alias = "codeberg")]
    Forgejo,
}

impl Forge {
    pub const ALL: [Self; 3] = [Self::Github, Self::Gitlab, Self::Forgejo];

    pub fn label(self) -> &'static str {
        match self {
            Self::Github => "GitHub",
            Self::Gitlab => "GitLab",
            Self::Forgejo => "Forgejo or Gitea",
        }
    }
}

/// One program, exactly as stored in the config file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReleaseConfig {
    /// Package name, used on the command line and as the default program name.
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// `owner/name` on GitHub, or the project's address on any forge.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// What runs the forge; worked out from well-known hosts when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forge: Option<Forge>,
    /// The address of the latest release's JSON, for forges upgr doesn't know.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api: String,
    /// Glob picking the download by file name, such as `*linux-amd64.tar.gz`.
    /// Alternatives are separated by `|`. Left out, upgr picks one for this computer.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub asset: String,
    /// Programs to install from the download. Defaults to `name`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bin: Vec<String>,
    /// Where programs go: `~/.local/bin`, or `/usr/local/bin` with `root`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bin_dir: String,
    /// Also take releases marked as pre-releases.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub prerelease: bool,
    /// Shell snippet that installs the download instead of copying programs.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub install: String,
    /// Shell snippet that undoes `install`, run when the program is removed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub uninstall: String,
    /// Install and remove with privilege escalation.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
}

/// Where a project lives.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Location {
    forge: Forge,
    /// `https://host`.
    base: String,
    /// `owner/name`, or `group/subgroup/name` on GitLab.
    path: String,
}

impl ReleaseConfig {
    #[cfg(test)]
    pub fn example() -> Self {
        Self {
            name: "ripgrep".into(),
            description: "Searches files for a pattern, fast".into(),
            repo: "BurntSushi/ripgrep".into(),
            bin: vec!["rg".into()],
            ..Self::default()
        }
    }

    fn location(&self) -> Result<Location, String> {
        let name = self.name.trim();
        let repo = self.repo.trim().trim_end_matches('/');
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        let (base, path) = match repo.split_once("://") {
            Some((scheme @ ("https" | "http"), rest)) => match rest.split_once('/') {
                Some((host, path)) => (format!("{scheme}://{host}"), path),
                None => (format!("{scheme}://{rest}"), ""),
            },
            Some(_) => {
                return Err(format!(
                    "{name}: repo `{repo}` must be an https:// address or owner/name"
                ));
            }
            None => ("https://github.com".to_owned(), repo),
        };
        let segments: Vec<&str> = path.split('/').collect();
        let plain = |part: &&str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        if segments.len() < 2 || !segments.iter().all(plain) {
            return Err(format!(
                "{name}: repo `{repo}` should look like owner/name or https://host/owner/name"
            ));
        }
        let host = base
            .split_once("://")
            .map_or("", |(_, host)| host)
            .to_ascii_lowercase();
        let known = match host.as_str() {
            "github.com" => Some(Forge::Github),
            "gitlab.com" => Some(Forge::Gitlab),
            "codeberg.org" => Some(Forge::Forgejo),
            host if host.contains("gitlab") => Some(Forge::Gitlab),
            host if host.contains("forgejo") || host.contains("gitea") => Some(Forge::Forgejo),
            _ => None,
        };
        let forge = self.forge.or(known).ok_or_else(|| {
            format!("{name}: can't tell what runs {host}; set forge to github, gitlab or forgejo")
        })?;
        Ok(Location {
            forge,
            base,
            path: path.to_owned(),
        })
    }

    /// The address of the newest release's JSON.
    pub fn api_url(&self) -> Result<String, String> {
        if !self.api.trim().is_empty() {
            return Ok(self.api.trim().to_owned());
        }
        let Location { forge, base, path } = self.location()?;
        Ok(match (forge, self.prerelease) {
            (Forge::Github, prerelease) => {
                let api = if base == "https://github.com" {
                    "https://api.github.com".to_owned()
                } else {
                    format!("{base}/api/v3")
                };
                let latest = if prerelease {
                    "releases?per_page=1"
                } else {
                    "releases/latest"
                };
                format!("{api}/repos/{path}/{latest}")
            }
            (Forge::Forgejo, false) => format!("{base}/api/v1/repos/{path}/releases/latest"),
            (Forge::Forgejo, true) => format!("{base}/api/v1/repos/{path}/releases?limit=1"),
            (Forge::Gitlab, prerelease) => {
                let project = path.replace('/', "%2F");
                let latest = if prerelease {
                    "releases?per_page=1"
                } else {
                    "releases/permalink/latest"
                };
                format!("{base}/api/v4/projects/{project}/{latest}")
            }
        })
    }

    /// The project's web page, when it is on a known forge.
    pub fn web_url(&self) -> Option<String> {
        self.location()
            .ok()
            .map(|location| format!("{}/{}", location.base, location.path))
    }

    /// The programs to install.
    pub fn bins(&self) -> Vec<&str> {
        let bins: Vec<&str> = self
            .bin
            .iter()
            .map(|bin| bin.trim())
            .filter(|bin| !bin.is_empty())
            .collect();
        if bins.is_empty() {
            vec![self.name.trim()]
        } else {
            bins
        }
    }

    /// Where programs are installed, with `~` expanded.
    pub fn bin_path(&self) -> PathBuf {
        match self.bin_dir.trim() {
            "" if self.root => PathBuf::from("/usr/local/bin"),
            "" => home().join(".local/bin"),
            dir => expand_home(dir),
        }
    }

    /// The files the default install puts in place; none when `install` is set.
    fn targets(&self) -> Vec<PathBuf> {
        if !self.install.trim().is_empty() {
            return Vec::new();
        }
        let dir = self.bin_path();
        self.bins().into_iter().map(|bin| dir.join(bin)).collect()
    }

    /// Checks the definition.
    pub fn validate(&self) -> Result<(), String> {
        let name = self.name.trim();
        if !is_valid_name(name) {
            return Err(format!(
                "release name `{name}` must start with a letter or digit and use only letters, \
                 digits, `-`, `_`, `.` or `+`"
            ));
        }
        let api = self.api.trim();
        if self.repo.trim().is_empty() && api.is_empty() {
            return Err(format!(
                "{name}: give the repo it's released from, like owner/name"
            ));
        }
        if !self.repo.trim().is_empty() {
            self.location()?;
        }
        if !api.is_empty()
            && (!["https://", "http://", "file://"]
                .iter()
                .any(|scheme| api.starts_with(scheme))
                || !is_url_safe(api))
        {
            return Err(format!("{name}: api `{api}` must be an https:// address"));
        }
        let asset = self.asset.trim();
        let glob = |c: char| c.is_ascii_alphanumeric() || "._-+*?[]!|".contains(c);
        if !asset.chars().all(glob) {
            return Err(format!(
                "{name}: asset `{asset}` may only use letters, digits, `. _ - +`, the wildcards \
                 `* ? [ ]` and `|` between alternatives"
            ));
        }
        if let Some(bin) = self.bin.iter().find(|bin| !is_valid_name(bin.trim())) {
            return Err(format!(
                "{name}: bin `{bin}` must be a plain file name, like `rg`"
            ));
        }
        let dir = self.bin_path();
        // `has_root`, not `is_absolute`: the install script runs in a POSIX
        // shell, where `/usr/local/bin` is a full path on Windows too.
        if !dir.has_root() || dir.components().any(|c| c == Component::ParentDir) {
            return Err(format!(
                "{name}: bin_dir `{}` must be a full path or start with `~/`",
                self.bin_dir.trim()
            ));
        }
        Ok(())
    }
}

/// Characters that may appear in an address without quoting trouble.
fn is_url_safe(url: &str) -> bool {
    url.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&()*+,;=%".contains(c) && c != '\'')
}

/// Checks every release and that no two share a name or install the same file.
pub(crate) fn validate_all(releases: &[ReleaseConfig]) -> Result<(), String> {
    let mut names = HashSet::new();
    let mut files = HashSet::new();
    for release in releases {
        release.validate()?;
        if !names.insert(release.name.trim()) {
            return Err(format!(
                "release `{}` is defined twice",
                release.name.trim()
            ));
        }
        for file in release.targets() {
            if !files.insert(file.clone()) {
                return Err(format!(
                    "{}: another release already installs {}",
                    release.name.trim(),
                    file.display()
                ));
            }
        }
    }
    Ok(())
}

/// Where upgr records what it installed: `$XDG_DATA_HOME/upgr/releases`.
pub(crate) fn state_root() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| home().join(".local/share"))
        .join("upgr")
        .join("releases")
}

/// Download names for this operating system, in lower case.
fn os_pattern() -> &'static str {
    if cfg!(target_os = "macos") {
        "*darwin*|*macos*|*apple*|*osx*"
    } else if cfg!(windows) {
        "*windows*|*win64*|*win32*|*-win-*|*_win_*|*-win.*"
    } else {
        "*linux*"
    }
}

/// File-name patterns, in lower case, that name this computer's processor.
fn arch_pattern() -> &'static str {
    // One macOS build often runs on both kinds of Mac.
    if cfg!(target_os = "macos") {
        return match std::env::consts::ARCH {
            "aarch64" => "*aarch64*|*arm64*|*universal*",
            _ => "*x86_64*|*x86-64*|*amd64*|*x64*|*universal*",
        };
    }
    match std::env::consts::ARCH {
        "x86_64" => "*x86_64*|*x86-64*|*amd64*|*x64*",
        "aarch64" => "*aarch64*|*arm64*",
        "arm" => "*armv7*|*armhf*|*arm-*",
        "riscv64" => "*riscv64*",
        "x86" => "*i686*|*i386*|*x86*",
        "powerpc64" => "*ppc64le*|*powerpc64le*",
        "s390x" => "*s390x*",
        "loongarch64" => "*loongarch64*|*loong64*",
        _ => "*",
    }
}

/// Downloads that are never the program itself, in lower case.
const NOT_PROGRAMS: &str = "*.sha256|*.sha256sum|*.sha512|*.sha512sum|*.md5|*.b3|*.sig|*.asc|\
     *.minisig|*.pem|*.crt|*.sbom|*.spdx|*.txt|*.json|*.jsonl|*.yml|*.yaml|*.deb|*.rpm|*.apk|\
     *.msi|*.exe|*.dmg|*.pkg|*.vsix|*.whl|*-src.*|*_src.*|*source*";

/// Every configured release as one [`Manager`].
pub(crate) struct ReleaseSource {
    meta: Meta,
    releases: Vec<Release>,
    available: bool,
    /// List the newest release and the download it would pick instead of what is installed.
    probe: bool,
}

impl ReleaseSource {
    /// Validates `releases` and builds the source.
    pub(crate) fn new(releases: Vec<ReleaseConfig>) -> Result<Self, String> {
        validate_all(&releases)?;
        Ok(Self {
            meta: Meta::new(
                ID,
                "Releases",
                "Programs downloaded from GitHub, GitLab, Forgejo or Gitea releases",
                Category::Custom,
            ),
            releases: releases.into_iter().map(Release::new).collect(),
            available: which("curl").is_some() && super::has_posix_shell(),
            probe: false,
        })
    }

    /// A source for trying out one definition: its installed list shows the newest release
    /// and, as the description, the download that would be picked. Nothing is installed.
    pub(crate) fn probe(config: ReleaseConfig) -> Result<Self, String> {
        let mut source = Self::new(vec![config])?;
        source.probe = true;
        Ok(source)
    }

    /// Records state in `dir` instead of [`state_root`], so tests leave the real one alone.
    #[cfg(test)]
    fn state_in(mut self, dir: &std::path::Path) -> Self {
        for release in &mut self.releases {
            release.state = dir
                .join(release.config.name.trim())
                .to_string_lossy()
                .into_owned();
        }
        self
    }

    fn release(&self, name: &str) -> Option<&Release> {
        self.releases
            .iter()
            .find(|release| release.config.name.trim() == name)
    }

    fn each(&self, names: &[String], script: impl Fn(&Release) -> CommandSpec) -> Vec<CommandSpec> {
        names
            .iter()
            .map(|name| match self.release(name) {
                Some(release) => script(release),
                None => shell(&[
                    PRELUDE.to_owned(),
                    format!(
                        "fail {} {}",
                        quote(name),
                        quote(
                            "no release with this name is set up; add it in Settings › Releases \
                             or to the config file"
                        )
                    ),
                ]),
            })
            .collect()
    }
}

impl Manager for ReleaseSource {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn supports(&self, kind: OpKind) -> bool {
        !matches!(kind, OpKind::Refresh | OpKind::Clean)
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        Some(match op {
            Operation::Installed if self.probe => {
                vec![parallel(self.releases.iter().map(Release::probe_query))]
            }
            Operation::Installed => {
                let lines: Vec<String> =
                    self.releases.iter().map(Release::installed_query).collect();
                vec![shell(&lines)]
            }
            Operation::Updates => vec![parallel(self.releases.iter().map(Release::updates_query))],
            Operation::Search(query) => {
                let query = query.trim().to_lowercase();
                let lines: Vec<String> = self
                    .releases
                    .iter()
                    .filter(|release| release.matches(&query))
                    .map(Release::search_query)
                    .collect();
                if lines.is_empty() {
                    Vec::new()
                } else {
                    vec![shell(&lines)]
                }
            }
            Operation::Upgrade => self
                .releases
                .iter()
                .map(|release| release.deploy(opts, true))
                .collect(),
            Operation::Install(names) => self.each(names, |release| release.deploy(opts, false)),
            Operation::Remove(names) => self.each(names, |release| release.remove(opts)),
            Operation::Refresh | Operation::Clean => return None,
        })
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        parse::tab_rows(stdout)
            .filter_map(|columns| {
                let release = self.release(columns.first()?)?;
                let column = |index: usize| columns.get(index).and_then(|text| parse::text(text));
                let package =
                    Package::named(release.config.name.trim()).description(release.summary());
                Some(match kind {
                    OpKind::Search => package.installed(column(1).as_deref() == Some("installed")),
                    OpKind::Updates => package.version(column(1)).new_version(column(2)),
                    OpKind::Installed if self.probe => {
                        package.version(column(1)).description(column(2))
                    }
                    _ => package.version(column(1)),
                })
            })
            .collect()
    }
}

/// A release with its addresses and paths resolved.
struct Release {
    config: ReleaseConfig,
    api: String,
    /// Whether to send `$GITHUB_TOKEN`, which only github.com and GitHub Enterprise should see.
    github: bool,
    state: String,
    bin_dir: String,
}

impl Release {
    fn new(config: ReleaseConfig) -> Self {
        let api = config.api_url().unwrap_or_default();
        let github = config.api.trim().is_empty()
            && config
                .location()
                .is_ok_and(|location| location.forge == Forge::Github);
        let state = state_root()
            .join(config.name.trim())
            .to_string_lossy()
            .into_owned();
        let bin_dir = config.bin_path().to_string_lossy().into_owned();
        Self {
            config,
            api,
            github,
            state,
            bin_dir,
        }
    }

    fn name(&self) -> Cow<'_, str> {
        quote(self.config.name.trim())
    }

    fn summary(&self) -> Option<String> {
        parse::text(&self.config.description)
            .or_else(|| self.config.web_url())
            .or_else(|| parse::text(&self.api))
    }

    fn matches(&self, query: &str) -> bool {
        [
            &self.config.name,
            &self.config.description,
            &self.config.repo,
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(query))
    }

    fn fail(&self, message: &str) -> String {
        format!("fail {} {}", self.name(), quote(message))
    }

    fn host(&self) -> &str {
        let rest = self.api.split_once("://").map_or("", |(_, rest)| rest);
        match rest.split('/').next() {
            Some(host) if !host.is_empty() => host,
            _ => &self.api,
        }
    }

    /// Sets `$tag` and `$json` from the newest release, explaining what went wrong if it can't.
    fn fetch(&self) -> Vec<String> {
        let curl = r"curl -sSL -w '\n%{http_code}'";
        let get = if self.github {
            format!(
                r#"get() {{ if [ -n "${{GITHUB_TOKEN:-}}" ]; then {curl} -H "Authorization: Bearer $GITHUB_TOKEN" "$1"; else {curl} "$1"; fi; }}"#
            )
        } else {
            format!(r#"get() {{ {curl} "$1"; }}"#)
        };
        vec![
            get,
            format!(
                "resp=$(get {}) || {}",
                quote(&self.api),
                self.fail(&format!("could not connect to {}", self.host()))
            ),
            r#"code=$(printf '%s\n' "$resp" | tail -n 1)"#.to_owned(),
            r#"json=$(printf '%s\n' "$resp" | sed '$d')"#.to_owned(),
            format!(
                "case \"$code\" in\n  2*|000) ;;\n  404) {} ;;\n  403|429) {} ;;\n  *) fail {} \"the forge answered with HTTP $code\" ;;\nesac",
                self.fail(&format!(
                    "no releases found at {}; check its repo, and that it publishes releases",
                    self.api
                )),
                self.fail(if self.github {
                    "GitHub is limiting requests; try again later, or set GITHUB_TOKEN to a token \
                     of yours to be allowed more"
                } else {
                    "the forge is limiting requests; try again later"
                }),
                self.name(),
            ),
            r#"tag=$(printf '%s\n' "$json" | grep -oE '"tag_name" *: *"[^"]*"' | head -n 1 | sed -E 's/.*"([^"]*)"$/\1/')"#
                .to_owned(),
            format!(r#"[ -n "$tag" ] || {}"#, self.fail("has no published releases yet")),
        ]
    }

    /// Defines `pick`, which reads download addresses and prints the one to install.
    fn pick(&self) -> String {
        let asset = self.config.asset.trim();
        if asset.is_empty() {
            format!(
                r#"pick() {{
  # Patterns open with ( so that bash 3.2, macOS's sh, doesn't take their
  # ) for the end of the $( ).
  c=$(while IFS= read -r u; do
    n=$(printf '%s' "${{u##*/}}" | tr 'A-Z' 'a-z')
    case "$n" in ({NOT_PROGRAMS}) continue ;; esac
    case "$n" in ({}) ;; (*) continue ;; esac
    case "$n" in ({}) printf '%s\n' "$u" ;; esac
  done)
  printf '%s\n' "$c" | grep musl | head -n 1 | grep . || printf '%s\n' "$c" | head -n 1
}}"#,
                os_pattern(),
                arch_pattern()
            )
        } else {
            format!(
                r#"pick() {{ while IFS= read -r u; do case "${{u##*/}}" in {asset}) printf '%s\n' "$u"; return ;; esac; done; }}"#
            )
        }
    }

    /// Runs `body` in the directory `dir` (a shell word), with escalation when the release asks for it.
    fn privileged(&self, body: &str, dir: &str, opts: &Options) -> String {
        match opts.escalator.as_deref().filter(|_| self.config.root) {
            Some(escalator) => format!(
                "{} env UPGR_NAME=\"$UPGR_NAME\" UPGR_VERSION=\"$UPGR_VERSION\" \
                 UPGR_OLD=\"$UPGR_OLD\" UPGR_FILE=\"$UPGR_FILE\" UPGR_DIR=\"$UPGR_DIR\" \
                 UPGR_BIN_DIR=\"$UPGR_BIN_DIR\" sh -c {}",
                quote(escalator),
                quote(&format!("set -e\ncd {dir}\n{}", body.trim()))
            ),
            None => format!("(\ncd {dir}\n{}\n)", body.trim()),
        }
    }

    fn installed_query(&self) -> String {
        format!(
            "if [ -f {state} ]; then printf '%s\\t%s\\n' {} \"$(head -n 1 {state})\"; fi",
            self.name(),
            state = quote(&self.state),
        )
    }

    fn updates_query(&self) -> String {
        let mut lines = vec![
            format!("[ -f {} ] || exit 0", quote(&self.state)),
            format!("old=$(head -n 1 {})", quote(&self.state)),
        ];
        lines.extend(self.fetch());
        lines.push(format!(
            r#"[ "$tag" = "$old" ] || printf '%s\t%s\t%s\n' {} "$old" "$tag""#,
            self.name()
        ));
        lines.join("\n")
    }

    fn probe_query(&self) -> String {
        let mut lines = self.fetch();
        lines.extend([
            self.pick(),
            URLS.to_owned(),
            r#"url=$(printf '%s\n' "$urls" | pick)"#.to_owned(),
            r"file=${url##*/}".to_owned(),
            r#"if [ -n "$file" ]; then d="Would download $file"; else d="No download fits; set asset to choose one"; fi"#.to_owned(),
            format!(r#"printf '%s\t%s\t%s\n' {} "$tag" "$d""#, self.name()),
        ]);
        lines.join("\n")
    }

    fn search_query(&self) -> String {
        format!(
            "if [ -f {} ]; then printf '%s\\tinstalled\\n' {name}; else printf '%s\\t\\n' {name}; fi",
            quote(&self.state),
            name = self.name(),
        )
    }

    /// Downloads, checks, unpacks and installs the newest release.
    ///
    /// With `only_updates`, releases that aren't installed or are current are left alone.
    fn deploy(&self, opts: &Options, only_updates: bool) -> CommandSpec {
        let state = quote(&self.state).into_owned();
        let mut lines = vec![
            "set -e".to_owned(),
            PRELUDE.to_owned(),
            format!("printf '==> %s\\n' {}", self.name()),
        ];
        if only_updates {
            lines.push(format!(
                "[ -f {state} ] || {{ printf '%s is not installed, so there is nothing to update\\n' {}; exit 0; }}",
                self.name()
            ));
        }
        lines.push(format!("old=$(head -n 1 {state} 2>/dev/null || true)"));
        lines.extend(self.fetch());
        if only_updates {
            lines.push(format!(
                r#"if [ "$tag" = "$old" ]; then printf '%s is up to date at %s\n' {} "$tag"; exit 0; fi"#,
                self.name()
            ));
        }
        let wanted = match self.config.asset.trim() {
            "" => "this computer".to_owned(),
            asset => asset.to_owned(),
        };
        lines.extend([
            self.pick(),
            URLS.to_owned(),
            r#"url=$(printf '%s\n' "$urls" | pick)"#.to_owned(),
            format!(
                r#"[ -n "$url" ] || fail {} "no download of $tag fits {}; set asset to choose one""#,
                self.name(),
                wanted.replace(['"', '\\', '$', '`'], "")
            ),
            r"file=${url##*/}".to_owned(),
            r"file=${file%%\?*}".to_owned(),
            r"work=$(mktemp -d)".to_owned(),
            r#"trap 'rm -rf "$work"' EXIT"#.to_owned(),
            r#"cd "$work""#.to_owned(),
            r#"printf 'Downloading %s %s\n' "$file" "$tag""#.to_owned(),
            r#"curl -fsSL -o "$file" "$url""#.to_owned(),
            VERIFY.to_owned(),
            UNPACK.to_owned(),
            format!(
                r#"export UPGR_NAME={} UPGR_VERSION="$tag" UPGR_OLD="$old" UPGR_FILE="$work/$file" UPGR_DIR="$work/x" UPGR_BIN_DIR={}"#,
                self.name(),
                quote(&self.bin_dir)
            ),
        ]);
        let mut record = vec![r#""$tag""#.to_owned()];
        if self.config.install.trim().is_empty() {
            lines.extend(self.install_programs(opts));
            record.extend(
                self.config
                    .targets()
                    .iter()
                    .map(|path| quote(&path.to_string_lossy()).into_owned()),
            );
        } else {
            lines.push(self.privileged(&self.config.install, r#""$UPGR_DIR""#, opts));
        }
        lines.extend([
            format!(r#"mkdir -p "$(dirname {state})""#),
            format!("printf '%s\\n' {} > {state}.tmp", record.join(" ")),
            format!("mv -f {state}.tmp {state}"),
            format!(r#"printf '%s is now at %s\n' {} "$tag""#, self.name()),
        ]);
        shell(&lines)
    }

    /// Finds each program in the unpacked download and copies it into `bin_dir`.
    fn install_programs(&self, opts: &Options) -> Vec<String> {
        let bins = self.config.bins();
        let mut lines = Vec::new();
        let mut installs = Vec::new();
        for (index, bin) in bins.iter().enumerate() {
            let var = format!("found_{index}");
            lines.push(format!(
                r#"{var}=$(find "$work/x" -type f -name {} | head -n 1)"#,
                quote(bin)
            ));
            if bins.len() == 1 {
                // A download that is the program itself, or an archive of just it, under any name.
                lines.push(format!(
                    r#"if [ -z "${var}" ] && [ "$(find "$work/x" -type f | wc -l)" -eq 1 ]; then {var}=$(find "$work/x" -type f); fi"#
                ));
            }
            lines.push(format!(
                r#"[ -n "${var}" ] || {}"#,
                self.fail(&format!(
                    "the download has no file named {bin}; set bin to the names of its programs"
                ))
            ));
            let target =
                quote(&format!("{}/{bin}", self.bin_dir.trim_end_matches('/'))).into_owned();
            installs.push((var, target));
        }
        match opts.escalator.as_deref().filter(|_| self.config.root) {
            Some(escalator) => {
                let body: Vec<String> = installs
                    .iter()
                    .enumerate()
                    .map(|(index, (_, target))| install(&format!(r#""${}""#, index + 1), target))
                    .collect();
                let args: Vec<String> = installs
                    .iter()
                    .map(|(var, _)| format!(r#""${var}""#))
                    .collect();
                lines.push(format!(
                    "{} sh -c {} sh {}",
                    quote(escalator),
                    quote(&format!("set -e\n{}", body.join("\n"))),
                    args.join(" ")
                ));
            }
            None => lines.extend(
                installs
                    .iter()
                    .map(|(var, target)| install(&format!(r#""${var}""#), target)),
            ),
        }
        lines.extend(
            installs
                .iter()
                .map(|(_, target)| format!("printf 'Installed %s\\n' {target}")),
        );
        lines
    }

    fn remove(&self, opts: &Options) -> CommandSpec {
        let state = quote(&self.state).into_owned();
        let mut lines = vec![
            "set -e".to_owned(),
            PRELUDE.to_owned(),
            format!("printf '==> %s\\n' {}", self.name()),
            format!(
                "[ -f {state} ] || {}",
                self.fail("isn't installed, so there is nothing to remove")
            ),
            format!("old=$(head -n 1 {state})"),
            format!(
                r#"export UPGR_NAME={} UPGR_VERSION= UPGR_OLD="$old" UPGR_FILE= UPGR_DIR= UPGR_BIN_DIR={}"#,
                self.name(),
                quote(&self.bin_dir)
            ),
        ];
        if !self.config.uninstall.trim().is_empty() {
            lines.push(self.privileged(&self.config.uninstall, "/", opts));
        }
        // The files recorded at install time, as arguments, so names with spaces survive.
        lines.push(format!(
            "set --\nwhile IFS= read -r f; do if [ -n \"$f\" ]; then set -- \"$@\" \"$f\"; fi; done <<EOF\n$(tail -n +2 {state})\nEOF"
        ));
        let rm = r#"rm -f -- "$@""#;
        lines.push(
            match opts.escalator.as_deref().filter(|_| self.config.root) {
                Some(escalator) => format!(
                    r#"if [ "$#" -gt 0 ]; then {} sh -c {} sh "$@"; fi"#,
                    quote(escalator),
                    quote(rm)
                ),
                None => format!(r#"if [ "$#" -gt 0 ]; then {rm}; fi"#),
            },
        );
        lines.extend([
            format!("rm -f {state}"),
            format!("printf 'Removed %s\\n' {}", self.name()),
        ]);
        shell(&lines)
    }
}

/// Copies `source` to `target` as an executable, making its directory.
/// Without GNU's `install -D`, which macOS and the BSDs lack.
fn install(source: &str, target: &str) -> String {
    format!(r#"mkdir -p "$(dirname {target})" && install -m 755 {source} {target}"#)
}

/// Sets `$urls` to the release's download addresses, one per line.
const URLS: &str = r#"urls=$(printf '%s\n' "$json" | grep -oE '"(browser_download_url|direct_asset_url)" *: *"[^"]*"' | sed -E 's/.*"([^"]*)"$/\1/')"#;

/// Checks the download against a published SHA-256 checksum, if the release has one.
const VERIFY: &str = r#"lower() { printf '%s' "$1" | tr 'A-Z' 'a-z'; }
sums=
for u in $urls; do
  case "$(lower "${u##*/}")" in "$(lower "$file").sha256"|"$(lower "$file").sha256sum") sums=$u; break ;; esac
done
if [ -z "$sums" ]; then
  for u in $urls; do
    case "$(lower "${u##*/}")" in *sha256sums*|*checksums*|*sha256.txt|*sha256sum.txt) sums=$u; break ;; esac
  done
fi
if [ -n "$sums" ]; then
  curl -fsSL -o upgr-checksums "$sums"
  want=$(awk -v f="$file" 'NF == 1 { print $1; exit } { n = $NF; sub(/^\*/, "", n); sub(/^.*\//, "", n) } n == f { print $1; exit }' upgr-checksums)
  if [ -z "$want" ]; then
    printf 'The published checksums do not list %s, so it is not verified\n' "$file"
  elif [ "$want" = "$({ sha256sum "$file" 2>/dev/null || shasum -a 256 "$file"; } | cut -d ' ' -f 1)" ]; then
    printf 'Checksum verified\n'
  else
    printf '%s does not match its published SHA-256 checksum; it may be damaged or tampered with\n' "$file" >&2
    exit 1
  fi
else
  printf 'No checksum is published, so the download is not verified\n'
fi"#;

/// Unpacks the download into `$work/x`; a single file is copied there as it is.
const UNPACK: &str = r#"mkdir x
case "$file" in
  *.tar|*.tar.*|*.tgz|*.tbz|*.tbz2|*.txz|*.tzst) tar -xf "$file" -C x ;;
  *.zip) unzip -q "$file" -d x ;;
  *.gz) gzip -dc "$file" > "x/${file%.gz}" ;;
  *.xz) xz -dc "$file" > "x/${file%.xz}" ;;
  *.bz2) bzip2 -dc "$file" > "x/${file%.bz2}" ;;
  *.zst) zstd -dcq "$file" > "x/${file%.zst}" ;;
  *) cp "$file" "x/$file" ;;
esac"#;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::*;
    use crate::config::Config;
    use crate::engine::{Engine, Frontend};
    use crate::exec::CancelToken;
    use crate::manager::Registry;
    use crate::manager::testing::{file_url, pkgs};

    fn release(name: &str, repo: &str) -> ReleaseConfig {
        ReleaseConfig {
            name: name.into(),
            repo: repo.into(),
            ..ReleaseConfig::default()
        }
    }

    #[test]
    fn finds_the_api_of_each_forge() {
        let api = |config: ReleaseConfig| config.api_url().unwrap();
        assert_eq!(
            api(release("rg", "BurntSushi/ripgrep")),
            "https://api.github.com/repos/BurntSushi/ripgrep/releases/latest"
        );
        assert_eq!(
            api(ReleaseConfig {
                prerelease: true,
                ..release("rg", "https://github.com/BurntSushi/ripgrep.git")
            }),
            "https://api.github.com/repos/BurntSushi/ripgrep/releases?per_page=1"
        );
        assert_eq!(
            api(release("x", "https://codeberg.org/owner/x")),
            "https://codeberg.org/api/v1/repos/owner/x/releases/latest"
        );
        assert_eq!(
            api(release("x", "https://gitlab.com/group/sub/x/")),
            "https://gitlab.com/api/v4/projects/group%2Fsub%2Fx/releases/permalink/latest"
        );
        assert_eq!(
            api(ReleaseConfig {
                forge: Some(Forge::Github),
                ..release("x", "https://git.example.com/o/x")
            }),
            "https://git.example.com/api/v3/repos/o/x/releases/latest"
        );
        assert!(
            release("x", "https://git.example.com/o/x")
                .validate()
                .is_err(),
            "unknown hosts need a forge"
        );
    }

    #[test]
    fn rejects_bad_definitions() {
        let base = release("tool", "owner/tool");
        assert!(base.validate().is_ok());
        assert!(ReleaseConfig::example().validate().is_ok());
        let bad = [
            ReleaseConfig {
                name: "-x".into(),
                ..base.clone()
            },
            ReleaseConfig {
                repo: String::new(),
                ..base.clone()
            },
            ReleaseConfig {
                repo: "just-a-name".into(),
                ..base.clone()
            },
            ReleaseConfig {
                repo: "ssh://host/o/x".into(),
                ..base.clone()
            },
            ReleaseConfig {
                asset: "*.tar.gz; rm -rf ~".into(),
                ..base.clone()
            },
            ReleaseConfig {
                bin: vec!["../evil".into()],
                ..base.clone()
            },
            ReleaseConfig {
                bin_dir: "bin".into(),
                ..base.clone()
            },
            ReleaseConfig {
                api: "https://x/'$(id)'".into(),
                ..base.clone()
            },
        ];
        for config in bad {
            assert!(config.validate().is_err(), "{config:?} should be invalid");
        }
        assert!(validate_all(&[base.clone(), base.clone()]).is_err());
        let same_file = ReleaseConfig {
            name: "other".into(),
            bin: vec!["tool".into()],
            ..base.clone()
        };
        assert!(validate_all(&[base, same_file]).is_err());
    }

    #[test]
    fn installs_to_the_right_place() {
        let user = release("rg", "BurntSushi/ripgrep");
        assert_eq!(user.bin_path(), home().join(".local/bin"));
        assert_eq!(user.bins(), ["rg"]);
        let system = ReleaseConfig {
            root: true,
            bin: vec!["a".into(), "b".into()],
            ..user
        };
        assert_eq!(system.bin_path(), PathBuf::from("/usr/local/bin"));
        assert_eq!(
            system.targets(),
            [
                PathBuf::from("/usr/local/bin/a"),
                PathBuf::from("/usr/local/bin/b")
            ]
        );
    }

    #[test]
    fn escalates_one_step_and_sends_tokens_only_to_github() {
        let source = ReleaseSource::new(vec![
            ReleaseConfig {
                root: true,
                bin: vec!["a".into(), "b".into()],
                ..release("ab", "owner/ab")
            },
            release("cb", "https://codeberg.org/o/cb"),
        ])
        .unwrap();
        let opts = Options {
            assume_yes: true,
            escalator: Some("pkexec".into()),
        };
        let specs = source.commands(&Operation::Upgrade, &opts).unwrap();
        let github = &specs[0].args[1];
        assert_eq!(github.matches("pkexec").count(), 1, "{github}");
        assert!(github.contains("Authorization: Bearer $GITHUB_TOKEN"));
        assert!(!specs[1].args[1].contains("Authorization"));
        assert!(!source.supports(OpKind::Refresh));
        assert!(source.supports(OpKind::Remove));
    }

    // End-to-end tests against a fake forge made of local files.

    fn has_tools() -> bool {
        ["curl", "tar", "sha256sum"]
            .iter()
            .all(|tool| which(tool).is_some())
            && crate::manager::has_posix_shell()
    }

    /// Publishes `version` of a program called `tool` as `name`, returning its address.
    fn publish(dir: &Path, version: &str, name: &str) -> String {
        let stage = dir.join(format!("stage-{version}-{name}"));
        let inner = stage.join(format!("tool-{version}"));
        fs::create_dir_all(&inner).unwrap();
        fs::write(
            inner.join("tool"),
            format!("#!/bin/sh\necho {version} {name}\n"),
        )
        .unwrap();
        let status = Command::new("tar")
            .arg("-czf")
            .arg(dir.join(name))
            .arg("-C")
            .arg(&stage)
            .arg(format!("tool-{version}"))
            .status()
            .unwrap();
        assert!(status.success());
        file_url(&dir.join(name))
    }

    /// Writes a release with the given assets as the forge's latest.
    fn release_json(dir: &Path, tag: &str, assets: &[String]) {
        let assets: Vec<String> = assets
            .iter()
            .map(|url| format!(r#"{{"name": "x", "browser_download_url": "{url}"}}"#))
            .collect();
        fs::write(
            dir.join("latest.json"),
            format!(
                "{{\n  \"tag_name\": \"{tag}\",\n  \"assets\": [\n    {}\n  ]\n}}\n",
                assets.join(",\n    ")
            ),
        )
        .unwrap();
    }

    fn checksum(dir: &Path, name: &str, sums: &str) -> String {
        let output = Command::new("sha256sum")
            .arg(name)
            .current_dir(dir)
            .output()
            .unwrap();
        fs::write(dir.join(sums), output.stdout).unwrap();
        file_url(&dir.join(sums))
    }

    fn engine(releases: Vec<ReleaseConfig>, state: &Path) -> Engine {
        let source = ReleaseSource::new(releases).unwrap().state_in(state);
        let registry = Registry::new(vec![std::sync::Arc::new(source)], &[]).unwrap();
        Engine::new(Config::default(), registry, Frontend::Graphical)
    }

    /// Publishes a checksum file that holds only the hash of `of`.
    fn bare_checksum(dir: &Path, of: &str, sums: &str) -> String {
        let output = Command::new("sha256sum")
            .arg(of)
            .current_dir(dir)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        let hash = text.split_whitespace().next().unwrap_or_default();
        fs::write(dir.join(sums), format!("{hash}\n")).unwrap();
        file_url(&dir.join(sums))
    }

    fn run(engine: &Engine, operation: Operation) -> crate::Result<Vec<String>> {
        let plan = engine.plan(ID, operation)?;
        let mut lines = Vec::new();
        engine
            .task()
            .run_streaming(&plan, &CancelToken::default(), &mut |line| {
                lines.push(line.text);
            })?;
        Ok(lines)
    }

    /// Runs an installed test program, a shell script, and returns what it printed.
    fn program(bin: &Path) -> String {
        // Through sh, since Windows can't start a script by itself.
        let output = Command::new("sh").arg(bin).output().unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// The name of `version`'s download for this computer. On Linux it is the
    /// musl build, which should win over the gnu one published beside it.
    fn download(version: &str) -> String {
        let arch = std::env::consts::ARCH;
        if cfg!(target_os = "macos") {
            format!("tool-{version}-{arch}-apple-darwin.tar.gz")
        } else if cfg!(windows) {
            format!("tool-{version}-{arch}-pc-windows-msvc.tar.gz")
        } else {
            format!("tool-{version}-{arch}-unknown-linux-musl.tar.gz")
        }
    }

    #[test]
    fn installs_verifies_updates_and_removes() {
        if !has_tools() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let forge = root.path().join("forge");
        fs::create_dir_all(&forge).unwrap();
        let arch = std::env::consts::ARCH;
        let wanted = download("1.0");
        let assets = vec![
            publish(
                &forge,
                "1.0",
                &format!("tool-1.0-{arch}-unknown-linux-gnu.tar.gz"),
            ),
            publish(&forge, "1.0", &wanted),
            publish(&forge, "1.0", "tool-1.0-sparc-apple-darwin.tar.gz"),
            checksum(&forge, &wanted, &format!("{wanted}.sha256")),
        ];
        release_json(&forge, "v1.0", &assets);
        let bin_dir = root.path().join("bin");
        let config = ReleaseConfig {
            name: "tool".into(),
            api: file_url(&forge.join("latest.json")),
            bin_dir: bin_dir.to_string_lossy().into_owned(),
            ..ReleaseConfig::default()
        };
        let name = config.name.clone();
        let source = engine(vec![config], &root.path().join("state"));

        assert_eq!(source.query(ID, Operation::Installed).unwrap(), []);
        let log = run(&source, Operation::Install(pkgs(&[&name]))).unwrap();
        assert!(log.iter().any(|l| l == "Checksum verified"), "{log:?}");
        assert_eq!(
            program(&bin_dir.join("tool")),
            format!("1.0 {wanted}"),
            "this computer's download, and on Linux musl over gnu"
        );
        let installed = source.query(ID, Operation::Installed).unwrap();
        assert_eq!(installed[0].version.as_deref(), Some("v1.0"));
        assert_eq!(source.query(ID, Operation::Updates).unwrap(), []);

        // A damaged download is refused and the installed version is kept.
        let next = download("1.1");
        let url = publish(&forge, "1.1", &next);
        let sums = bare_checksum(&forge, &wanted, &format!("{next}.sha256"));
        release_json(&forge, "v1.1", &[url.clone(), sums]);
        let updates = source.query(ID, Operation::Updates).unwrap();
        assert_eq!(updates[0].version.as_deref(), Some("v1.0"));
        assert_eq!(updates[0].new_version.as_deref(), Some("v1.1"));
        let err = run(&source, Operation::Upgrade).unwrap_err();
        assert!(err.to_string().contains("does not match"), "{err}");
        assert_eq!(program(&bin_dir.join("tool")), format!("1.0 {wanted}"));

        let sums = checksum(&forge, &next, &format!("{next}.sha256"));
        release_json(&forge, "v1.1", &[url, sums]);
        run(&source, Operation::Upgrade).unwrap();
        assert_eq!(program(&bin_dir.join("tool")), format!("1.1 {next}"));
        let log = run(&source, Operation::Upgrade).unwrap();
        assert!(
            log.iter().any(|l| l.ends_with("is up to date at v1.1")),
            "{log:?}"
        );

        run(&source, Operation::Remove(pkgs(&[&name]))).unwrap();
        assert!(!bin_dir.join("tool").exists());
        assert_eq!(source.query(ID, Operation::Installed).unwrap(), []);
    }

    #[test]
    fn installs_a_bare_download_or_runs_its_own_step() {
        if !has_tools() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let forge = root.path().join("forge");
        fs::create_dir_all(&forge).unwrap();
        fs::write(
            forge.join("Thing-2.0-x86_64.AppImage"),
            "#!/bin/sh\necho thing\n",
        )
        .unwrap();
        let url = file_url(&forge.join("Thing-2.0-x86_64.AppImage"));
        release_json(&forge, "2.0", &[url]);
        let bin_dir = root.path().join("bin");
        let api = file_url(&forge.join("latest.json"));
        let appimage = ReleaseConfig {
            name: "thing".into(),
            api: api.clone(),
            asset: "*.AppImage".into(),
            bin_dir: bin_dir.to_string_lossy().into_owned(),
            ..ReleaseConfig::default()
        };
        let custom = ReleaseConfig {
            name: "custom".into(),
            api,
            asset: "*.AppImage".into(),
            install: format!(
                r#"cp "$UPGR_FILE" {}/"custom-$UPGR_VERSION""#,
                quote(&root.path().to_string_lossy())
            ),
            uninstall: format!(r"rm {}/custom-*", quote(&root.path().to_string_lossy())),
            ..ReleaseConfig::default()
        };
        let names = [appimage.name.clone(), custom.name.clone()];
        let source = engine(vec![appimage, custom], &root.path().join("state"));
        run(&source, Operation::Install(names.to_vec())).unwrap();
        assert_eq!(program(&bin_dir.join(&names[0])), "thing");
        assert!(root.path().join("custom-2.0").exists());

        let found = source
            .query(ID, Operation::Search("custom".into()))
            .unwrap();
        assert!(found[0].installed);
        run(&source, Operation::Remove(names.to_vec())).unwrap();
        assert!(!bin_dir.join(&names[0]).exists());
        assert!(!root.path().join("custom-2.0").exists());
    }

    #[test]
    fn probing_shows_the_pick_without_installing() {
        if !has_tools() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let asset = download("3.0");
        let url = publish(root.path(), "3.0", &asset);
        release_json(root.path(), "v3.0", &[url]);
        let config = ReleaseConfig {
            name: "tool".into(),
            api: file_url(&root.path().join("latest.json")),
            ..ReleaseConfig::default()
        };
        let probe = ReleaseSource::probe(config).unwrap();
        let found = engine(Vec::new(), root.path())
            .query_with(&probe, Operation::Installed)
            .unwrap();
        assert_eq!(found[0].version.as_deref(), Some("v3.0"));
        assert_eq!(
            found[0].description.as_deref(),
            Some(format!("Would download {asset}").as_str())
        );
    }

    #[test]
    fn explains_missing_releases() {
        if !has_tools() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        release_json(root.path(), "v1", &[]);
        let config = ReleaseConfig {
            name: "empty".into(),
            api: file_url(&root.path().join("latest.json")),
            ..ReleaseConfig::default()
        };
        let name = config.name.clone();
        let source = engine(vec![config], &root.path().join("state"));
        let err = run(&source, Operation::Install(pkgs(&[&name]))).unwrap_err();
        assert!(err.to_string().contains("set asset to choose one"), "{err}");
        fs::remove_file(root.path().join("latest.json")).unwrap();
        let err = run(&source, Operation::Install(pkgs(&[&name]))).unwrap_err();
        assert!(err.to_string().contains("could not connect"), "{err}");
    }
}
