//! End-to-end tests of the `upgr` binary, using custom managers so no real package manager runs.
//!
//! The fake managers are POSIX shell scripts, so these run on Unix only.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

/// A config with a well-behaved `fake` manager and a failing `broken` one.
fn fixture() -> (TempDir, PathBuf) {
    fixture_with("")
}

/// [`fixture`] with `extra` appended to the config.
fn fixture_with(extra: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("upgraded");
    let config = format!(
        r#"
# Found at fixed paths rather than on PATH, so the isolated PATH can't hide
# them: Homebrew (also on CI's Linux runners), and macOS's own updates.
[managers.brew]
enabled = false
[managers.softwareupdate]
enabled = false
[managers.macports]
enabled = false

[[custom]]
id = "fake"
name = "Fake"
description = "A pretend package manager"

[custom.commands]
search = "printf 'gamma  A gamma tool\nalpha  The first letter\n'"
installed = "printf 'alpha 1.0\nbeta 2.0\n'"
updates = "printf 'alpha 1.0 -> 1.1\n'"
upgrade = "echo upgrading; touch '{marker}'"
install = "echo installing {{packages}}"
remove = "echo removing {{packages}}"

[[custom]]
id = "broken"
name = "Broken"

[custom.commands]
installed = "echo 'database is locked' >&2; exit 3"
upgrade = "echo 'database is locked' >&2; exit 3"
{extra}
"#,
        marker = marker.display()
    );
    let path = dir.path().join("config.toml");
    fs::write(&path, config).unwrap();
    (dir, path)
}

/// A second source that also has gamma, under its app id.
const OTHER: &str = r#"
[[custom]]
id = "other"
name = "Other"

[custom.commands]
search = "printf 'org.example.gamma 3.0\n'"
installed = "printf 'beta 2.0\n'"
install = "echo other-installing {packages}"
remove = "echo other-removing {packages}"
"#;

/// Runs upgr with a `PATH` holding only what the fixtures need, so no real
/// package manager on the machine is detected, asked or run.
fn upgr(config: &Path) -> Command {
    let bin = config.parent().unwrap().join("isolated-bin");
    if !bin.exists() {
        fs::create_dir_all(&bin).unwrap();
        for tool in ["sh", "touch", "sleep"] {
            let found = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .map(|dir| dir.join(tool))
                .find(|path| path.exists())
                .unwrap();
            std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
        }
    }
    let mut cmd = Command::cargo_bin("upgr").unwrap();
    cmd.env("PATH", &bin)
        .env("UPGR_CONFIG", config)
        .env("NO_COLOR", "1")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        // macOS has a display whenever it isn't reached over SSH.
        .env("SSH_CONNECTION", "test")
        .env_remove("RUST_LOG");
    cmd
}

#[test]
fn managers_reports_custom_capabilities() {
    let (_dir, config) = fixture();
    let output = upgr(&config).args(["sources", "--json"]).output().unwrap();
    assert!(output.status.success());
    let managers: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let fake = managers
        .as_array()
        .and_then(|list| list.iter().find(|m| m["id"] == "fake"))
        .unwrap();
    assert_eq!(fake["available"], true);
    assert_eq!(fake["category"], "custom");
    assert_eq!(
        fake["capabilities"],
        serde_json::json!([
            "search",
            "installed",
            "updates",
            "upgrade",
            "install",
            "remove"
        ])
    );
}

#[test]
fn search_prints_json() {
    let (_dir, config) = fixture();
    let output = upgr(&config)
        .args(["search", "gam", "-m", "fake", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["packages"][0]["name"], "gamma");
    assert_eq!(report["packages"][0]["manager"], "fake");
    assert_eq!(report["packages"][0]["description"], "A gamma tool");
    assert_eq!(report["errors"], serde_json::json!([]));
}

#[test]
fn list_filters_by_name() {
    let (_dir, config) = fixture();
    upgr(&config)
        .args(["list", "alp", "-m", "fake"])
        .assert()
        .success()
        .stdout(predicate::str::contains("alpha").and(predicate::str::contains("beta").not()));
}

#[test]
fn updates_show_versions() {
    let (_dir, config) = fixture();
    upgr(&config)
        .args(["updates", "-m", "fake"])
        .assert()
        .success()
        .stdout(predicate::str::contains("alpha").and(predicate::str::contains("1.0 → 1.1")))
        .stdout(predicate::str::contains("1 update from 1 source"));
}

#[test]
fn one_failing_source_does_not_fail_a_query() {
    let (_dir, config) = fixture();
    upgr(&config)
        .args(["list", "-m", "fake,broken"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Another program is already changing packages",
        ))
        .stdout(predicate::str::contains("alpha"));
    upgr(&config)
        .args(["list", "-m", "broken"])
        .assert()
        .failure();
}

#[test]
fn upgrade_runs_each_manager_and_summarises() {
    let (dir, config) = fixture();
    upgr(&config)
        .args(["up", "-m", "fake,broken"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("==> Fake").and(predicate::str::contains("==> Broken")))
        .stdout(predicate::str::contains("Summary"))
        .stderr(
            predicate::str::contains("database is locked")
                .and(predicate::str::contains("exit code 3")),
        );
    assert!(dir.path().join("upgraded").exists());
}

#[test]
fn dry_run_changes_nothing() {
    let (dir, config) = fixture();
    upgr(&config)
        .args(["upgrade", "--dry-run", "-m", "fake"])
        .assert()
        .success()
        .stdout(predicate::str::contains("$ sh -c"));
    assert!(!dir.path().join("upgraded").exists());
}

#[test]
fn install_quotes_and_validates_packages() {
    let (_dir, config) = fixture();
    upgr(&config)
        .args(["install", "-m", "fake", "gamma"])
        .assert()
        .success()
        .stdout(predicate::str::contains("installing gamma"));
    upgr(&config)
        .args(["install", "-m", "fake", "--", "--evil"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid package name `--evil`"));
}

#[test]
fn install_finds_the_only_source() {
    let (_dir, config) = fixture();
    upgr(&config)
        .args(["i", "gamma"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Installing gamma from Fake · only source",
        ))
        .stdout(predicate::str::contains("installing gamma"));
}

#[test]
fn install_asks_or_follows_preferences_when_several_sources_have_it() {
    let (_dir, config) = fixture_with(OTHER);
    upgr(&config)
        .args(["i", "gamma"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "gamma is in 2 sources: fake:gamma, other:org.example.gamma",
        ))
        .stdout(predicate::str::contains("Nothing was installed"));
    upgr(&config)
        .args(["-y", "i", "gamma"])
        .assert()
        .success()
        .stdout(predicate::str::contains("first of 2 (--yes)"))
        .stdout(predicate::str::contains("installing gamma"));
    upgr(&config)
        .args(["add", "other:gamma"])
        .assert()
        .success()
        .stdout(predicate::str::contains("gamma → org.example.gamma"))
        .stdout(predicate::str::contains(
            "other-installing org.example.gamma",
        ));
    upgr(&config)
        .args(["i", "gamma", "--from", "other"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "other-installing org.example.gamma",
        ));

    let (_dir, config) = fixture_with(&format!("{OTHER}\n[install]\nprefer = [\"other\"]\n"));
    upgr(&config)
        .args(["i", "gamma"])
        .assert()
        .success()
        .stdout(predicate::str::contains("from Other · preferred"));
}

#[test]
fn install_reports_missing_packages_and_installs_nothing() {
    let (_dir, config) = fixture();
    upgr(&config)
        .args(["i", "gamma", "nonexistent"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "no source has a package called `nonexistent`",
        ))
        .stdout(predicate::str::contains("installing").not());
}

#[test]
fn remove_finds_where_a_package_is_installed() {
    let (_dir, config) = fixture_with(OTHER);
    upgr(&config)
        .args(["rm", "alpha"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Removing alpha 1.0 from Fake"))
        .stdout(predicate::str::contains("removing alpha"));
    upgr(&config)
        .args(["-y", "r", "beta"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("beta is installed from 2 sources"));
    upgr(&config)
        .args(["r", "other:beta"])
        .assert()
        .success()
        .stdout(predicate::str::contains("other-removing beta"));
}

#[test]
fn unknown_and_unsupported_managers_are_errors() {
    let (_dir, config) = fixture();
    upgr(&config)
        .args(["up", "-m", "nope"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unknown source `nope`"));
    upgr(&config)
        .args(["clean", "-m", "fake"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("does not support `clean`"));
}

#[test]
fn config_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sub/config.toml");
    upgr(&path)
        .args(["config", "path"])
        .assert()
        .success()
        .stdout(predicate::str::contains("sub/config.toml"));
    upgr(&path).args(["config", "init"]).assert().success();
    assert!(path.exists());
    upgr(&path)
        .args(["config", "init"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--force"));
    upgr(&path)
        .args(["config", "init", "--force"])
        .assert()
        .success();
    upgr(&path)
        .args(["config", "check"])
        .assert()
        .success()
        .stdout(predicate::str::contains("is valid"));
    upgr(&path)
        .args(["config", "show"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[general]"));
}

#[test]
fn invalid_config_is_reported_with_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "[[custom]]\nid = \"Bad Id\"\n").unwrap();
    upgr(&path)
        .arg("managers")
        .assert()
        .failure()
        .stderr(predicate::str::contains("config.toml").and(predicate::str::contains("Bad Id")));
}

#[test]
fn prints_completions_and_help() {
    let (_dir, config) = fixture();
    upgr(&config)
        .args(["completions", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("_upgr"));
    upgr(&config)
        .assert()
        .success()
        .stdout(predicate::str::contains("Usage: upgr"))
        .stdout(predicate::str::contains("i, install <pkg>..."));
}

/// Two sources needing root: one runs as root, the other escalates by itself
/// twice, like an AUR helper installing each package it builds. They write
/// to the directory upgr runs in. Their `sudo` notes each start in
/// `sudo.log`, then runs its command as the user, or refuses with `refuse`.
fn needing_root(refuse: bool) -> (TempDir, Command) {
    let (dir, config) = fixture_with(
        r#"
[general]
escalation = "sudo"

[[custom]]
id = "system"
name = "System"
root = true

[custom.commands]
upgrade = "touch system"

[[custom]]
id = "helper"
name = "Helper"

[custom.commands]
upgrade = "sudo touch one && sudo touch two"
"#,
    );
    let mut cmd = upgr(&config);
    let sudo = dir.path().join("isolated-bin/sudo");
    let then = if refuse { "exit 1" } else { r#"exec "$@""# };
    fs::write(
        &sudo,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\n[ \"$1\" = -k ] && shift\n{then}\n",
            dir.path().join("sudo.log").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&sudo, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    cmd.current_dir(dir.path())
        .env("XDG_RUNTIME_DIR", dir.path());
    (dir, cmd)
}

#[test]
fn a_task_asks_for_root_once() {
    let (dir, mut cmd) = needing_root(false);
    cmd.args(["up", "-m", "system,helper"]).assert().success();
    for file in ["system", "one", "two"] {
        assert!(dir.path().join(file).exists(), "{file} wasn't made");
    }
    let log = fs::read_to_string(dir.path().join("sudo.log")).unwrap();
    let starts: Vec<&str> = log.lines().collect();
    assert_eq!(starts.len(), 1, "{log}");
    assert!(
        starts[0].starts_with("-k ") && starts[0].contains(" elevate "),
        "{log}"
    );
    let left: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("upgr-root-")
        })
        .collect();
    assert!(left.is_empty(), "the session outlived its task");
}

#[test]
fn a_refused_password_isnt_asked_for_again_in_the_task() {
    let (dir, mut cmd) = needing_root(true);
    cmd.args(["up", "-m", "system,helper"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "administrator access was not granted",
        ));
    assert!(!dir.path().join("system").exists());
    let log = fs::read_to_string(dir.path().join("sudo.log")).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
}
