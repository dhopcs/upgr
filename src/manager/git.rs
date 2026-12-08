//! Programs built from source, kept up to date from their git repositories.
//!
//! Every `[[git]]` entry in the config is one repository, and together they
//! make up one source with the id [`ID`]. Each repository is a package: it
//! counts as installed once its directory is a git checkout, and it has an update
//! when the branch or tag it follows has moved past what was built.
//!
//! Updating fetches, fast-forwards (or checks out the newest matching tag),
//! updates submodules and then runs the repository's own `build` and `install`
//! steps. upgr records the commit it built in [`INSTALLED_REF`], so a build
//! that fails after pulling is tried again at the next update instead of being
//! forgotten. Until upgr has built a checkout once, whatever is checked out
//! counts as installed, so directories built by hand can be adopted as they are.
//!
//! Like every manager, this only *describes* work: each operation is a POSIX
//! shell script, shown in full before it runs.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse, quote,
};
use crate::exec::which;

/// The id of the source made of every configured repository.
pub(crate) const ID: &str = "git";

/// The ref where upgr records the commit it last built and installed.
pub(crate) const INSTALLED_REF: &str = "refs/upgr/installed";

/// One repository, exactly as stored in the config file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GitRepoConfig {
    /// Package name, used on the command line and as the default directory name.
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Where to clone from. Optional when `dir` already holds a checkout.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The checkout's directory; `~/` is the home directory. Defaults to [`default_root`]`/<name>`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// Follow this branch of `origin` instead of the checked-out branch's upstream.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// Follow the newest tag matching this glob, such as `v*`, in version order.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tags: String,
    /// Shell snippet that builds, run in the checkout as the user.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub build: String,
    /// Shell snippet that installs the build, run in the checkout.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub install: String,
    /// Shell snippet that undoes `install`, run before the checkout is deleted.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub uninstall: String,
    /// Run `install` and `uninstall` with privilege escalation.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
}

/// What a repository follows to decide whether there is an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow<'a> {
    /// Whatever remote branch the checked-out branch tracks.
    Upstream,
    /// A branch of `origin`.
    Branch(&'a str),
    /// The newest tag matching a glob, in version order.
    Tags(&'a str),
}

impl GitRepoConfig {
    #[cfg(test)]
    pub fn example() -> Self {
        Self {
            name: "neovim".into(),
            description: "Vim-based text editor".into(),
            url: "https://github.com/neovim/neovim.git".into(),
            tags: "v*".into(),
            build: "make CMAKE_BUILD_TYPE=Release".into(),
            install: "make install".into(),
            root: true,
            ..Self::default()
        }
    }

    /// The same repository without whitespace around any of its fields.
    fn trimmed(&self) -> Self {
        let trim = |text: &String| text.trim().to_owned();
        Self {
            name: trim(&self.name),
            description: trim(&self.description),
            url: trim(&self.url),
            dir: trim(&self.dir),
            branch: trim(&self.branch),
            tags: trim(&self.tags),
            build: trim(&self.build),
            install: trim(&self.install),
            uninstall: trim(&self.uninstall),
            root: self.root,
        }
    }

    pub fn follow(&self) -> Follow<'_> {
        match (self.branch.trim(), self.tags.trim()) {
            (_, tags) if !tags.is_empty() => Follow::Tags(tags),
            (branch, _) if !branch.is_empty() => Follow::Branch(branch),
            _ => Follow::Upstream,
        }
    }

    /// The checkout's directory, with `~` expanded.
    pub fn path(&self) -> PathBuf {
        let dir = self.dir.trim();
        if dir.is_empty() {
            return default_root().join(self.name.trim());
        }
        expand_home(dir)
    }

    pub fn validate(&self) -> Result<(), String> {
        let name = self.name.trim();
        if !is_valid_name(name) {
            return Err(format!(
                "git repository name `{name}` must start with a letter or digit and use only \
                 letters, digits, `-`, `_`, `.` or `+`"
            ));
        }
        if self.url.trim().is_empty() && self.dir.trim().is_empty() {
            return Err(format!(
                "{name}: give a url to clone from, or the dir of a checkout you already have"
            ));
        }
        for (field, value) in [
            ("url", &self.url),
            ("branch", &self.branch),
            ("tags", &self.tags),
        ] {
            let value = value.trim();
            if value.starts_with('-') || value.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(format!(
                    "{name}: {field} `{value}` can't contain spaces or start with `-`"
                ));
            }
        }
        if !self.branch.trim().is_empty() && !self.tags.trim().is_empty() {
            return Err(format!("{name}: follow either a branch or tags, not both"));
        }
        let dir = self.dir.trim();
        let path = self.path();
        if !path.is_absolute() {
            return Err(format!(
                "{name}: dir `{dir}` must be a full path or start with `~/`"
            ));
        }
        if path.components().any(|c| c == Component::ParentDir) {
            return Err(format!("{name}: dir `{dir}` can't contain `..`"));
        }
        // The directory is deleted when the repository is removed, so it must not hold anything else.
        if home().starts_with(&path) {
            return Err(format!(
                "{name}: dir `{dir}` must be a directory of its own, not your home directory or one above it"
            ));
        }
        Ok(())
    }
}

/// Checks every repository and that no two share a name or a directory.
pub(crate) fn validate_all(repos: &[GitRepoConfig]) -> Result<(), String> {
    let mut names = HashSet::new();
    let mut dirs = HashSet::new();
    for repo in repos {
        repo.validate()?;
        if !names.insert(repo.name.trim()) {
            return Err(format!(
                "git repository `{}` is defined twice",
                repo.name.trim()
            ));
        }
        if !dirs.insert(repo.path()) {
            return Err(format!(
                "{}: another git repository already uses {}",
                repo.name.trim(),
                repo.path().display()
            ));
        }
    }
    Ok(())
}

/// Where repositories without a `dir` are cloned: `$XDG_DATA_HOME/upgr/src`.
pub(crate) fn default_root() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| home().join(".local/share"))
        .join("upgr")
        .join("src")
}

pub(super) fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

pub(super) fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home(),
        Some(rest) if rest.starts_with('/') => home().join(rest.trim_start_matches('/')),
        _ => PathBuf::from(path),
    }
}

pub(super) fn is_valid_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c))
}

/// Build and install steps that fit a project, guessed from its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Suggestion {
    /// The build system, in words.
    pub kind: &'static str,
    pub build: &'static str,
    pub install: &'static str,
    /// Whether `install` writes outside the home directory.
    pub root: bool,
}

/// Guesses the steps for the project in `dir`, or `None` if nothing is recognised.
pub(crate) fn suggest(dir: &Path) -> Option<Suggestion> {
    let has = |file: &str| dir.join(file).exists();
    let suggestion = |kind, build, install, root| Suggestion {
        kind,
        build,
        install,
        root,
    };
    Some(if has("Cargo.toml") {
        suggestion("Cargo", "", "cargo install --locked --path .", false)
    } else if has("meson.build") {
        suggestion(
            "Meson",
            "[ -d build ] || meson setup build --buildtype=release\nmeson compile -C build",
            "meson install -C build",
            true,
        )
    } else if has("CMakeLists.txt") {
        suggestion(
            "CMake",
            "cmake -B build -DCMAKE_BUILD_TYPE=Release\ncmake --build build --parallel",
            "cmake --install build",
            true,
        )
    } else if has("configure") {
        suggestion(
            "Autotools",
            "[ -f Makefile ] || ./configure\nmake -j\"$(nproc)\"",
            "make install",
            true,
        )
    } else if has("autogen.sh") {
        suggestion(
            "Autotools",
            "[ -f Makefile ] || { ./autogen.sh && ./configure; }\nmake -j\"$(nproc)\"",
            "make install",
            true,
        )
    } else if has("Makefile") || has("makefile") || has("GNUmakefile") {
        suggestion("Make", "make -j\"$(nproc)\"", "make install", true)
    } else if has("go.mod") {
        suggestion("Go", "", "go install ./...", false)
    } else if has("pyproject.toml") || has("setup.py") {
        suggestion("Python", "", "pipx install --force .", false)
    } else {
        return None;
    })
}

/// Every configured repository as one [`Manager`].
pub(crate) struct GitSource {
    meta: Meta,
    repos: Vec<Repo>,
    available: bool,
}

impl GitSource {
    /// Validates `repos` and builds the source.
    pub(crate) fn new(repos: Vec<GitRepoConfig>) -> Result<Self, String> {
        let repos: Vec<GitRepoConfig> = repos.iter().map(GitRepoConfig::trimmed).collect();
        validate_all(&repos)?;
        Ok(Self {
            meta: Meta::new(
                ID,
                "Built from source",
                "Programs you build yourself from git, pulled and rebuilt when they change",
                Category::Custom,
            ),
            repos: repos.into_iter().map(Repo::new).collect(),
            available: which("git").is_some() && super::has_posix_shell(),
        })
    }

    fn repo(&self, name: &str) -> Option<&Repo> {
        self.repos.iter().find(|repo| repo.config.name == name)
    }

    /// One script per named repository, or a failing one for names nobody configured.
    fn each(&self, names: &[String], script: impl Fn(&Repo) -> CommandSpec) -> Vec<CommandSpec> {
        names
            .iter()
            .map(|name| match self.repo(name) {
                Some(repo) => script(repo),
                None => shell(&[
                    PRELUDE.to_owned(),
                    format!(
                        "fail {} {}",
                        quote(name),
                        quote(
                            "no git repository with this name is set up; add it in Settings › \
                             Built from source or to the config file"
                        )
                    ),
                ]),
            })
            .collect()
    }
}

impl Manager for GitSource {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn supports(&self, kind: OpKind) -> bool {
        kind != OpKind::Clean
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let specs = match op {
            Operation::Installed => {
                let mut lines = vec![PRELUDE.to_owned()];
                lines.extend(self.repos.iter().map(Repo::installed_query));
                vec![shell(&lines)]
            }
            Operation::Updates => vec![parallel(self.repos.iter().map(Repo::updates_query))],
            Operation::Search(query) => {
                let query = query.trim().to_lowercase();
                let lines: Vec<String> = self
                    .repos
                    .iter()
                    .filter(|repo| repo.matches(&query))
                    .map(Repo::search_query)
                    .collect();
                if lines.is_empty() {
                    Vec::new()
                } else {
                    vec![shell(&lines)]
                }
            }
            Operation::Refresh => self.repos.iter().map(Repo::refresh).collect(),
            Operation::Upgrade => self.repos.iter().map(|repo| repo.upgrade(opts)).collect(),
            Operation::Install(names) => self.each(names, |repo| repo.install(opts)),
            Operation::Remove(names) => self.each(names, |repo| repo.remove(opts)),
            Operation::Clean => return None,
        };
        // Without a terminal to answer in, a credential prompt would wait forever.
        let unattended = op.kind().is_query() || op.kind() == OpKind::Refresh || opts.assume_yes;
        Some(
            specs
                .into_iter()
                .map(|spec| {
                    if unattended {
                        spec.env("GIT_TERMINAL_PROMPT", "0")
                    } else {
                        spec
                    }
                })
                .collect(),
        )
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        parse::tab_rows(stdout)
            .filter_map(|columns| {
                let repo = self.repo(columns.first()?)?;
                let column = |index: usize| columns.get(index).and_then(|text| parse::text(text));
                let package = Package::named(&repo.config.name).description(repo.summary());
                Some(match kind {
                    OpKind::Search => package.installed(column(1).as_deref() == Some("installed")),
                    OpKind::Updates => package.version(column(1)).new_version(column(2)),
                    _ => package.version(column(1)),
                })
            })
            .collect()
    }
}

/// Defines `fail NAME MESSAGE`, which reports a problem with one repository and stops.
pub(super) const PRELUDE: &str = r#"fail() { printf '%s: %s\n' "$1" "$2" >&2; exit 1; }"#;

/// Succeeds when the current directory is the top of a git checkout, not just somewhere inside one.
/// Asks git for the path from the top rather than comparing paths, which Git for Windows writes
/// as `C:/...` and its `sh` as `/c/...`.
const AT_TOP: &str = r#"[ "$(git rev-parse --is-inside-work-tree 2>/dev/null)" = true ] && [ -z "$(git rev-parse --show-prefix)" ]"#;

/// Succeeds when `$target` brings nothing that `$installed` lacks.
const UP_TO_DATE: &str = r#"git merge-base --is-ancestor "$target" "$installed""#;

/// Sets `$installed` to the commit upgr last built, or else the checked-out one.
fn set_installed() -> String {
    format!(
        "installed=$(git rev-parse --verify --quiet '{INSTALLED_REF}^{{commit}}' || git rev-parse HEAD)"
    )
}

/// A readable name for `rev` (a shell word), such as `v0.10.2-45-gabc1234`.
fn describe(rev: &str) -> String {
    format!(r#""$(git describe --tags --always {rev})""#)
}

pub(super) fn shell(lines: &[String]) -> CommandSpec {
    CommandSpec::shell(lines.join("\n"))
}

/// Runs each script in its own background subshell, failing if any of them failed.
pub(super) fn parallel(scripts: impl Iterator<Item = String>) -> CommandSpec {
    let mut lines = vec![PRELUDE.to_owned(), "status=0".to_owned()];
    let mut waits = Vec::new();
    for (index, script) in scripts.enumerate() {
        lines.push(format!("(\n{script}\n) &\np{index}=$!"));
        waits.push(format!(r#"wait "$p{index}" || status=1"#));
    }
    lines.extend(waits);
    lines.push(r#"exit "$status""#.to_owned());
    shell(&lines)
}

/// A repository with its directory resolved.
struct Repo {
    config: GitRepoConfig,
    dir: String,
}

impl Repo {
    fn new(config: GitRepoConfig) -> Self {
        let dir = config.path().to_string_lossy().into_owned();
        Self { config, dir }
    }

    fn name(&self) -> Cow<'_, str> {
        quote(&self.config.name)
    }

    fn dir(&self) -> Cow<'_, str> {
        quote(&self.dir)
    }

    /// The text shown beside the name: the description, or else where it comes from.
    fn summary(&self) -> Option<String> {
        [&self.config.description, &self.config.url]
            .into_iter()
            .find_map(|text| parse::text(text))
            .or_else(|| Some(self.dir.clone()))
    }

    fn matches(&self, query: &str) -> bool {
        [
            &self.config.name,
            &self.config.description,
            &self.config.url,
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(query))
    }

    fn fail(&self, message: &str) -> String {
        format!("fail {} {}", self.name(), quote(message))
    }

    fn header(&self) -> String {
        format!("printf '==> %s\\n' {}", self.name())
    }

    /// Enters the checkout, or runs `otherwise` when there is none.
    fn enter_or(&self, otherwise: &str) -> String {
        format!("cd {} 2>/dev/null && {AT_TOP} || {otherwise}", self.dir())
    }

    fn fetch(&self) -> &'static str {
        match self.config.follow() {
            Follow::Upstream => "git fetch --quiet",
            Follow::Branch(_) => "git fetch --quiet origin",
            Follow::Tags(_) => "git fetch --quiet --tags --force origin",
        }
    }

    /// Sets `$target`, the commit an update would move to.
    fn set_target(&self) -> String {
        match self.config.follow() {
            Follow::Upstream => format!(
                "target=$(git rev-parse --verify --quiet '@{{upstream}}^{{commit}}') || {}",
                self.fail(
                    "the checked-out branch doesn't follow a remote branch; choose a branch or \
                     tags to follow"
                )
            ),
            Follow::Branch(branch) => format!(
                "target=$(git rev-parse --verify --quiet {}) || {}",
                quote(&format!("refs/remotes/origin/{branch}^{{commit}}")),
                self.fail(&format!("origin has no branch named {branch}"))
            ),
            Follow::Tags(pattern) => [
                format!(
                    "tag=$(git -c versionsort.suffix=- tag --list --sort=-version:refname {} | head -n 1)",
                    quote(pattern)
                ),
                format!(
                    r#"[ -n "$tag" ] || {}"#,
                    self.fail(&format!("no tags match {pattern}"))
                ),
                r#"target=$(git rev-parse --verify --quiet "refs/tags/$tag^{commit}")"#.to_owned(),
            ]
            .join("\n"),
        }
    }

    /// Moves the checkout to `$target`; never discards local work.
    fn checkout(&self) -> String {
        match self.config.follow() {
            Follow::Upstream => r#"git merge --ff-only --quiet "$target""#.to_owned(),
            Follow::Branch(branch) => format!(
                "git checkout --quiet {}\ngit merge --ff-only --quiet \"$target\"",
                quote(branch)
            ),
            Follow::Tags(_) => {
                r#"git -c advice.detachedHead=false checkout --quiet --detach "$target""#.to_owned()
            }
        }
    }

    /// Runs `snippet` in the checkout, with escalation when the repository asks for it.
    fn privileged(&self, snippet: &str, opts: &Options) -> String {
        match opts.escalator.as_deref().filter(|_| self.config.root) {
            Some(escalator) => format!(
                "{} env UPGR_REPO=\"$UPGR_REPO\" UPGR_DIR=\"$UPGR_DIR\" UPGR_OLD=\"$UPGR_OLD\" \
                 UPGR_NEW=\"$UPGR_NEW\" sh -c {}",
                quote(escalator),
                quote(&format!("set -e\ncd {}\n{snippet}", self.dir()))
            ),
            None => format!("(\n{snippet}\n)"),
        }
    }

    /// Describes the checkout to the user's steps through the environment.
    fn export(&self, new: &str) -> String {
        format!(
            r#"export UPGR_REPO={} UPGR_DIR={} UPGR_OLD="$installed" UPGR_NEW={new}"#,
            self.name(),
            self.dir()
        )
    }

    /// Submodules, build, install, then remembers what was built.
    fn deploy(&self, opts: &Options) -> Vec<String> {
        let mut lines = vec![
            "if [ -f .gitmodules ]; then git submodule update --init --recursive; fi".to_owned(),
            self.export(r#""$(git rev-parse HEAD)""#),
        ];
        if !self.config.build.is_empty() {
            lines.push(format!("(\n{}\n)", self.config.build));
        }
        if !self.config.install.is_empty() {
            lines.push(self.privileged(&self.config.install, opts));
        }
        lines.push(format!(
            "git update-ref -m 'upgr: built and installed' {INSTALLED_REF} HEAD"
        ));
        lines.push(format!(
            "printf '%s is now at %s\\n' {} {}",
            self.name(),
            describe("HEAD")
        ));
        lines
    }

    fn installed_query(&self) -> String {
        format!(
            "(\n{}\n{}\nprintf '%s\\t%s\\n' {} {}\n)",
            self.enter_or("exit 0"),
            set_installed(),
            self.name(),
            describe(r#""$installed""#),
        )
    }

    fn updates_query(&self) -> String {
        [
            self.enter_or("exit 0"),
            format!(
                // git ends some errors with advice; its first `fatal:` line says what happened.
                r#"out=$({} 2>&1) || fail {} "$({{ printf '%s\n' "$out" | grep -E '^(fatal|error):' || printf '%s\n' "$out"; }} | head -n 1)""#,
                self.fetch(),
                self.name()
            ),
            self.set_target(),
            set_installed(),
            format!("{UP_TO_DATE} && exit 0"),
            format!(
                "printf '%s\\t%s\\t%s\\n' {} {} {}",
                self.name(),
                describe(r#""$installed""#),
                describe(r#""$target""#)
            ),
        ]
        .join("\n")
    }

    fn search_query(&self) -> String {
        format!(
            "if (cd {} 2>/dev/null && {AT_TOP}); then printf '%s\\tinstalled\\n' {name}; \
             else printf '%s\\t\\n' {name}; fi",
            self.dir(),
            name = self.name(),
        )
    }

    fn refresh(&self) -> CommandSpec {
        shell(&[
            self.header(),
            self.enter_or("exit 0"),
            self.fetch().to_owned(),
        ])
    }

    fn upgrade(&self, opts: &Options) -> CommandSpec {
        let mut lines = vec![
            "set -e".to_owned(),
            PRELUDE.to_owned(),
            self.header(),
            self.enter_or(&format!(
                "{{ printf '%s is not cloned yet, so there is nothing to update\\n' {}; exit 0; }}",
                self.name()
            )),
            self.fetch().to_owned(),
            self.set_target(),
            set_installed(),
            format!(
                "if {UP_TO_DATE}; then printf '%s is up to date\\n' {}; exit 0; fi",
                self.name()
            ),
            self.checkout(),
        ];
        lines.extend(self.deploy(opts));
        shell(&lines)
    }

    fn install(&self, opts: &Options) -> CommandSpec {
        let url = &self.config.url;
        let clone = if url.is_empty() {
            self.fail("isn't cloned yet and has no url to clone it from")
        } else {
            let parent = Path::new(&self.dir)
                .parent()
                .map(|parent| quote(&parent.to_string_lossy()).into_owned())
                .unwrap_or_default();
            let branch = match self.config.follow() {
                Follow::Branch(branch) => format!(" --branch {}", quote(branch)),
                _ => String::new(),
            };
            format!(
                "installed=\n  mkdir -p {parent}\n  git clone{branch} -- {} {}\n  cd {}",
                quote(url),
                self.dir(),
                self.dir()
            )
        };
        let mut lines = vec![
            "set -e".to_owned(),
            PRELUDE.to_owned(),
            self.header(),
            format!(
                "if cd {} 2>/dev/null && {AT_TOP}; then\n  {}\n  {}\nelse\n  {clone}\nfi",
                self.dir(),
                set_installed(),
                self.fetch()
            ),
            self.set_target(),
            self.checkout(),
        ];
        lines.extend(self.deploy(opts));
        shell(&lines)
    }

    fn remove(&self, opts: &Options) -> CommandSpec {
        let mut lines = vec![
            "set -e".to_owned(),
            PRELUDE.to_owned(),
            self.header(),
            self.enter_or(&self.fail("isn't cloned, so there is nothing to remove")),
            format!(
                r#"[ -z "$(git status --porcelain)" ] || {}"#,
                self.fail("has changes that aren't committed; commit or discard them first")
            ),
            format!(
                r#"[ -z "$(git log --branches --not --remotes --oneline -n 1)" ] || {}"#,
                self.fail("has commits that aren't pushed anywhere; push them first")
            ),
            set_installed(),
            self.export("''"),
        ];
        if !self.config.uninstall.is_empty() {
            lines.push(self.privileged(&self.config.uninstall, opts));
        }
        lines.extend([
            "cd /".to_owned(),
            format!("rm -rf -- {}", self.dir()),
            format!("printf 'Removed %s\\n' {}", self.dir()),
        ]);
        shell(&lines)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::*;
    use crate::config::Config;
    use crate::engine::{Engine, Frontend};
    use crate::exec::CancelToken;
    use crate::manager::Registry;
    use crate::manager::testing::pkgs;

    fn repo(name: &str) -> GitRepoConfig {
        GitRepoConfig {
            name: name.into(),
            url: format!("https://example.com/{name}.git"),
            ..GitRepoConfig::default()
        }
    }

    fn script(spec: &CommandSpec) -> &str {
        assert_eq!(spec.program, "sh");
        &spec.args[1]
    }

    #[test]
    fn follows_branch_tags_or_upstream() {
        let mut config = repo("a");
        assert_eq!(config.follow(), Follow::Upstream);
        config.branch = "stable".into();
        assert_eq!(config.follow(), Follow::Branch("stable"));
        config.branch.clear();
        config.tags = "v*".into();
        assert_eq!(config.follow(), Follow::Tags("v*"));
    }

    #[test]
    fn resolves_dirs() {
        assert_eq!(repo("tool").path(), default_root().join("tool"));
        let mut config = repo("tool");
        config.dir = "~/src/tool".into();
        assert_eq!(config.path(), home().join("src/tool"));
        config.dir = "/opt/src/tool".into();
        assert_eq!(config.path(), PathBuf::from("/opt/src/tool"));
    }

    #[test]
    fn rejects_bad_definitions() {
        let bad = [
            GitRepoConfig {
                name: "-x".into(),
                ..repo("a")
            },
            GitRepoConfig {
                name: "a/b".into(),
                ..repo("a")
            },
            GitRepoConfig {
                url: String::new(),
                ..repo("a")
            },
            GitRepoConfig {
                url: "--upload-pack=evil".into(),
                ..repo("a")
            },
            GitRepoConfig {
                branch: "main".into(),
                tags: "v*".into(),
                ..repo("a")
            },
            GitRepoConfig {
                dir: "relative/path".into(),
                ..repo("a")
            },
            GitRepoConfig {
                dir: "~".into(),
                ..repo("a")
            },
            GitRepoConfig {
                dir: "/".into(),
                ..repo("a")
            },
            GitRepoConfig {
                dir: "~/src/../..".into(),
                ..repo("a")
            },
        ];
        for config in bad {
            assert!(config.validate().is_err(), "{config:?} should be invalid");
        }
        assert!(repo("ok").validate().is_ok());
        assert!(GitRepoConfig::example().validate().is_ok());
        let adopted = GitRepoConfig {
            name: "mine".into(),
            dir: "~/src/mine".into(),
            ..GitRepoConfig::default()
        };
        assert!(adopted.validate().is_ok(), "a dir alone is enough");

        assert!(validate_all(&[repo("a"), repo("a")]).is_err());
        let same_dir = |name: &str| GitRepoConfig {
            dir: "/srv/x".into(),
            ..repo(name)
        };
        assert!(validate_all(&[same_dir("a"), same_dir("b")]).is_err());
    }

    #[test]
    fn supports_everything_but_clean() {
        let source = GitSource::new(vec![repo("a")]).unwrap();
        for kind in OpKind::ALL {
            assert_eq!(
                source.supports(kind),
                source
                    .commands(&kind.probe(), &Options::default())
                    .is_some(),
                "{kind}"
            );
        }
        assert_eq!(source.capabilities().len(), OpKind::ALL.len() - 1);
    }

    #[test]
    fn escalates_only_install_steps() {
        let config = GitRepoConfig {
            build: "make".into(),
            install: "make install".into(),
            root: true,
            ..repo("tool")
        };
        let source = GitSource::new(vec![config]).unwrap();
        let opts = Options {
            assume_yes: true,
            escalator: Some("pkexec".into()),
        };
        let specs = source.commands(&Operation::Upgrade, &opts).unwrap();
        assert_eq!(specs.len(), 1);
        assert!(!specs[0].root, "the script itself runs as the user");
        assert!(
            specs[0]
                .env
                .contains(&("GIT_TERMINAL_PROMPT".into(), "0".into()))
        );
        let text = script(&specs[0]);
        assert!(text.contains("(\nmake\n)"), "{text}");
        assert!(text.contains("pkexec env UPGR_REPO="), "{text}");
        assert!(text.contains("sh -c 'set -e\ncd "), "{text}");
        assert!(text.contains("make install'"), "{text}");

        let interactive = Options::default();
        let specs = source.commands(&Operation::Upgrade, &interactive).unwrap();
        assert!(specs[0].env.is_empty(), "a terminal can answer prompts");
        assert!(script(&specs[0]).contains("(\nmake install\n)"));
    }

    #[test]
    fn unknown_names_fail_with_an_explanation() {
        if !crate::manager::has_posix_shell() {
            return;
        }
        let source = GitSource::new(vec![repo("a")]).unwrap();
        let specs = source
            .commands(&Operation::Install(pkgs(&["nope"])), &Options::default())
            .unwrap();
        let err = crate::exec::Runner::default()
            .capture(&specs[0])
            .unwrap_err();
        assert!(err.to_string().contains("nope: no git repository"), "{err}");
    }

    #[test]
    fn search_filters_without_running_anything_for_misses() {
        let source = GitSource::new(vec![
            GitRepoConfig {
                description: "A text editor".into(),
                ..repo("neovim")
            },
            repo("other"),
        ])
        .unwrap();
        let search = |q: &str| {
            source
                .commands(&Operation::Search(q.into()), &Options::default())
                .unwrap()
        };
        assert_eq!(search("zzz"), []);
        let text = search("EDITOR")[0].args[1].clone();
        assert!(text.contains("neovim") && !text.contains("other"), "{text}");
    }

    #[test]
    fn parses_tab_separated_rows() {
        let source = GitSource::new(vec![GitRepoConfig {
            description: "Thing".into(),
            ..repo("a")
        }])
        .unwrap();
        let updates = source.parse(OpKind::Updates, "a\tv1.0\tv1.1\nunknown\tx\ty\n");
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].version.as_deref(), Some("v1.0"));
        assert_eq!(updates[0].new_version.as_deref(), Some("v1.1"));
        assert_eq!(updates[0].description.as_deref(), Some("Thing"));
        let search = source.parse(OpKind::Search, "a\tinstalled\n");
        assert!(search[0].installed);
        assert!(!source.parse(OpKind::Search, "a\t\n")[0].installed);
    }

    #[test]
    fn suggests_steps_from_project_files() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(suggest(dir.path()), None);
        fs::write(dir.path().join("Makefile"), "").unwrap();
        assert_eq!(suggest(dir.path()).map(|s| s.kind), Some("Make"));
        fs::write(dir.path().join("CMakeLists.txt"), "").unwrap();
        let cmake = suggest(dir.path()).unwrap();
        assert_eq!(cmake.kind, "CMake");
        assert!(cmake.root);
        fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        let cargo = suggest(dir.path()).unwrap();
        assert_eq!(cargo.kind, "Cargo");
        assert!(!cargo.root);
    }

    // End-to-end tests against real repositories in a temporary directory.

    /// Runs git with a config that ignores the user's own settings.
    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=upgr",
                "-c",
                "user.email=upgr@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "tag.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// An upstream repository with one commit, tagged `v1.0`.
    fn upstream(root: &Path) -> PathBuf {
        let dir = root.join("upstream");
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "--quiet"]);
        fs::write(dir.join(".gitignore"), "built\n").unwrap();
        git(&dir, &["add", ".gitignore"]);
        commit(&dir, "1");
        git(&dir, &["tag", "v1.0"]);
        dir
    }

    fn commit(dir: &Path, version: &str) {
        fs::write(dir.join("VERSION"), version).unwrap();
        git(dir, &["add", "VERSION"]);
        git(dir, &["commit", "--quiet", "-m", version]);
    }

    fn engine(repos: Vec<GitRepoConfig>) -> Engine {
        let config = Config {
            git: repos,
            ..Config::default()
        };
        let registry = Registry::new(Vec::new(), &[])
            .and_then(|registry| registry.with_git(&config.git))
            .unwrap();
        Engine::new(config, registry, Frontend::Graphical)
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

    fn versions(packages: &[Package]) -> Vec<(String, Option<String>, Option<String>)> {
        packages
            .iter()
            .map(|p| (p.name.clone(), p.version.clone(), p.new_version.clone()))
            .collect()
    }

    fn has_git() -> bool {
        which("git").is_some() && crate::manager::has_posix_shell()
    }

    #[test]
    fn clones_builds_updates_and_removes() {
        if !has_git() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let upstream = upstream(root.path());
        let out = root.path().join("installed");
        let checkout = root.path().join("src/demo");
        let config = |build: &str| GitRepoConfig {
            name: "demo".into(),
            description: "A demo".into(),
            url: upstream.to_string_lossy().into_owned(),
            dir: checkout.to_string_lossy().into_owned(),
            build: build.into(),
            install: format!("cp built {}", quote(&out.to_string_lossy())),
            ..GitRepoConfig::default()
        };
        let good = engine(vec![config(
            r#"[ "$UPGR_REPO" = demo ] && cat VERSION > built"#,
        )]);

        assert_eq!(good.query(ID, Operation::Installed).unwrap(), []);
        let found = good.query(ID, Operation::Search("demo".into())).unwrap();
        assert!(!found[0].installed);

        let log = run(&good, Operation::Install(pkgs(&["demo"]))).unwrap();
        assert!(log.iter().any(|l| l == "demo is now at v1.0"), "{log:?}");
        assert_eq!(fs::read_to_string(&out).unwrap(), "1");
        assert_eq!(
            versions(&good.query(ID, Operation::Installed).unwrap()),
            [("demo".into(), Some("v1.0".into()), None)]
        );
        assert_eq!(good.query(ID, Operation::Updates).unwrap(), []);

        commit(&upstream, "2");
        let updates = good.query(ID, Operation::Updates).unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].version.as_deref(), Some("v1.0"));
        assert!(
            updates[0]
                .new_version
                .as_deref()
                .is_some_and(|v| v.starts_with("v1.0-1-g")),
            "{updates:?}"
        );

        // A build that fails after pulling is retried at the next update.
        let broken = engine(vec![config("echo 'compiler exploded' >&2; exit 1")]);
        let err = run(&broken, Operation::Upgrade).unwrap_err();
        assert!(err.to_string().contains("compiler exploded"), "{err}");
        assert_eq!(fs::read_to_string(&out).unwrap(), "1");
        assert_eq!(good.query(ID, Operation::Updates).unwrap().len(), 1);

        run(&good, Operation::Upgrade).unwrap();
        assert_eq!(fs::read_to_string(&out).unwrap(), "2");
        assert_eq!(good.query(ID, Operation::Updates).unwrap(), []);
        let log = run(&good, Operation::Upgrade).unwrap();
        assert!(log.iter().any(|l| l == "demo is up to date"), "{log:?}");

        // Removing refuses to throw away work.
        fs::write(checkout.join("notes.txt"), "mine").unwrap();
        let err = run(&good, Operation::Remove(pkgs(&["demo"]))).unwrap_err();
        assert!(err.to_string().contains("aren't committed"), "{err}");
        fs::remove_file(checkout.join("notes.txt")).unwrap();
        run(&good, Operation::Remove(pkgs(&["demo"]))).unwrap();
        assert!(!checkout.exists());
    }

    #[test]
    fn follows_the_newest_tag() {
        if !has_git() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let upstream = upstream(root.path());
        let source = engine(vec![GitRepoConfig {
            name: "tagged".into(),
            url: upstream.to_string_lossy().into_owned(),
            dir: root.path().join("tagged").to_string_lossy().into_owned(),
            tags: "v*".into(),
            ..GitRepoConfig::default()
        }]);
        run(&source, Operation::Install(pkgs(&["tagged"]))).unwrap();

        commit(&upstream, "2");
        git(&upstream, &["tag", "v1.10-rc1"]);
        commit(&upstream, "3");
        git(&upstream, &["tag", "v1.9"]);
        git(&upstream, &["tag", "nightly"]);
        commit(&upstream, "untagged");
        let updates = source.query(ID, Operation::Updates).unwrap();
        assert_eq!(
            versions(&updates),
            [(
                "tagged".into(),
                Some("v1.0".into()),
                Some("v1.10-rc1".into())
            )],
            "version order, release candidates before releases, other tags ignored"
        );
        run(&source, Operation::Upgrade).unwrap();
        assert_eq!(
            versions(&source.query(ID, Operation::Installed).unwrap()),
            [("tagged".into(), Some("v1.10-rc1".into()), None)]
        );
    }

    #[test]
    fn adopts_a_checkout_built_by_hand() {
        if !has_git() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let upstream = upstream(root.path());
        let mine = root.path().join("mine");
        git(
            root.path(),
            &["clone", "--quiet", &upstream.to_string_lossy(), "mine"],
        );
        let source = engine(vec![GitRepoConfig {
            name: "mine".into(),
            dir: mine.to_string_lossy().into_owned(),
            ..GitRepoConfig::default()
        }]);
        assert_eq!(
            versions(&source.query(ID, Operation::Installed).unwrap()),
            [("mine".into(), Some("v1.0".into()), None)]
        );
        commit(&upstream, "2");
        assert_eq!(source.query(ID, Operation::Updates).unwrap().len(), 1);

        // Local commits that diverge are never overwritten.
        commit(&mine, "local");
        let err = run(&source, Operation::Upgrade).unwrap_err();
        assert!(err.to_string().contains("ast-forward"), "{err}");
    }

    #[test]
    fn one_unreachable_repository_fails_the_check() {
        if !has_git() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let upstream = upstream(root.path());
        let clone = |name: &str| {
            git(
                root.path(),
                &["clone", "--quiet", &upstream.to_string_lossy(), name],
            );
            GitRepoConfig {
                name: name.into(),
                dir: root.path().join(name).to_string_lossy().into_owned(),
                ..GitRepoConfig::default()
            }
        };
        let repos = vec![clone("fine"), clone("gone")];
        fs::remove_dir_all(&upstream).unwrap();
        let source = engine(repos);
        let err = source.query(ID, Operation::Updates).unwrap_err();
        assert!(err.to_string().contains(": fatal:"), "{err}");
    }
}
