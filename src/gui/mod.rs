//! The graphical frontend, built with egui.

mod app;
mod background;
mod icons;
mod jobs;
mod state;
mod theme;
mod views;
mod widgets;

use std::path::PathBuf;

pub use app::{App, EngineFactory};

use crate::config::Config;
use crate::engine::{Engine, Frontend};

/// Opens the main window and blocks until it is closed.
///
/// Only one window runs at a time: if one is open already, it is brought to
/// the front instead. With background mode on, the background service is
/// started too, so closing the window leaves upgr in the tray.
pub fn run(config: Config, config_path: PathBuf) -> anyhow::Result<()> {
    use crate::service::{self, Page, ToGui, ipc};
    let paths = service::Paths::detect();
    let listener = match ipc::bind(&paths.gui_socket()) {
        Ok(Some(listener)) => Some(listener),
        Ok(None) => {
            let show = ToGui::Show {
                page: Page::Current,
            };
            if ipc::send(&paths.gui_socket(), &show).is_ok() {
                return Ok(());
            }
            None
        }
        Err(err) => {
            tracing::warn!("other upgr processes won't be able to reach this window: {err}");
            None
        }
    };
    if config.background.enabled
        && service::AVAILABLE
        && let Err(err) = service::start(&paths, &config_path)
    {
        tracing::warn!("could not start the background service: {err}");
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("upgr")
            .with_app_id("upgr")
            .with_inner_size([1120.0, 740.0])
            .with_min_inner_size([680.0, 440.0])
            .with_icon(window_icon()),
        ..eframe::NativeOptions::default()
    };
    let factory: EngineFactory = Box::new(|config| Engine::detect(config, Frontend::Graphical));
    // No config file yet means upgr has never been set up here: walk through the basics first.
    let first_launch = !config_path.exists();
    eframe::run_native(
        "upgr",
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc.egui_ctx.clone(), config, config_path, factory)
                .with_service_paths(paths);
            if let Some(listener) = listener {
                app.listen(listener);
            }
            if first_launch {
                app.start_setup();
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|err| anyhow::anyhow!("could not open a window: {err}"))
}

/// The window's icon, where the system takes one from the window: on Windows
/// and X11. Wayland and macOS find it through the desktop entry or the app bundle.
fn window_icon() -> egui::IconData {
    const SIZE: u32 = 128;
    egui::IconData {
        rgba: crate::icon::rgba(SIZE, crate::icon::Style::App { badge: false }),
        width: SIZE,
        height: SIZE,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use egui_kittest::Harness;
    use egui_kittest::kittest::{By, Queryable};

    use super::app::OwnSource;
    use super::jobs::JobStatus;
    use super::state::View;
    use super::*;
    use crate::config::Preset;
    use crate::exec::Escalation;
    use crate::manager::custom::CustomManagerConfig;
    use crate::manager::testing::{failing_script, file_url};
    use crate::manager::{OpKind, Registry};

    fn fake_config() -> Config {
        let commands = [
            (OpKind::Installed, "echo 'alpha 1.0'; echo 'beta 2.0'"),
            (OpKind::Updates, "echo 'alpha 1.0 -> 1.1'"),
            (
                OpKind::Search,
                "echo 'gamma  A gamma tool'; echo 'alpha  Already here'",
            ),
            (OpKind::Upgrade, "echo upgrading; sleep 30"),
            (OpKind::Install, "echo installed {packages}"),
            (OpKind::Remove, "echo removed {packages}"),
        ];
        Config {
            custom: vec![CustomManagerConfig {
                id: "fake".into(),
                name: "Fake Source".into(),
                description: "Pretends to manage packages".into(),
                commands: commands
                    .into_iter()
                    .map(|(k, v)| (k, v.to_owned()))
                    .collect::<BTreeMap<_, _>>(),
                ..CustomManagerConfig::default()
            }],
            ..Config::default()
        }
    }

    fn harness(path: &Path) -> Harness<'static, App> {
        harness_with(path, fake_config())
    }

    fn harness_with(path: &Path, config: Config) -> Harness<'static, App> {
        let factory: EngineFactory = Box::new(|config| {
            let registry = Registry::new(Vec::new(), &config.custom)
                .and_then(|registry| registry.with_git(&config.git))
                .and_then(|registry| registry.with_releases(&config.release))
                .map_err(crate::Error::InvalidSource)?;
            Ok(Engine::new(config, registry, Frontend::Graphical))
        });
        let dir = path.parent().unwrap();
        let app = App::new(egui::Context::default(), config, path.to_owned(), factory)
            .with_service_paths(crate::service::Paths::in_dir(dir));
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(|ui, app: &mut App| app.show(ui), app);
        harness.state_mut().mailbox.ctx = harness.ctx.clone();
        harness
    }

    /// Steps the UI until `done` holds, failing after a few seconds.
    fn wait_for(harness: &mut Harness<'_, App>, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(harness.state()) {
            assert!(Instant::now() < deadline, "timed out waiting for the UI");
            harness.step();
            std::thread::sleep(Duration::from_millis(10));
        }
        harness.run_steps(3);
    }

    fn open(harness: &mut Harness<'_, App>, view: View) {
        harness
            .get_by_label_contains(&format!("{}   {}", view.icon(), view.label()))
            .click();
        harness.run_steps(2);
        assert_eq!(harness.state().view, view);
    }

    #[test]
    fn every_page_renders() {
        let dir = tempfile::tempdir().unwrap();
        let mut harness = harness(&dir.path().join("config.toml"));
        wait_for(&mut harness, |app| {
            !app.any_loading(OpKind::Updates) && !app.any_loading(OpKind::Installed)
        });
        harness.get_by_label_contains("1 update available");
        harness.get_by_label(concat!("v", env!("CARGO_PKG_VERSION")));
        for view in View::ALL {
            open(&mut harness, view);
        }
    }

    #[test]
    fn lists_installed_and_updates() {
        let dir = tempfile::tempdir().unwrap();
        let mut harness = harness(&dir.path().join("config.toml"));
        wait_for(&mut harness, |app| {
            !app.any_loading(OpKind::Updates) && !app.any_loading(OpKind::Installed)
        });
        open(&mut harness, View::Installed);
        harness.get_by_label("alpha");
        harness.get_by_label("beta");
        open(&mut harness, View::Updates);
        harness.get_by_label("1.0 → 1.1");
    }

    #[test]
    fn search_then_install() {
        let dir = tempfile::tempdir().unwrap();
        let mut harness = harness(&dir.path().join("config.toml"));
        wait_for(&mut harness, |app| !app.any_loading(OpKind::Installed));
        open(&mut harness, View::Discover);
        harness.state_mut().browse.query = "gam".into();
        harness.get_by_label("Search").click();
        wait_for(&mut harness, |app| {
            !app.any_loading(OpKind::Search) && !app.browse.searched.is_empty()
        });
        harness.get_by_label("gamma");
        harness.get_by_label(&format!("{} Installed", super::icons::OK));

        harness.get_by_label("Install").click();
        harness.run_steps(6);
        harness.get_by_label_contains("echo installed gamma");
        harness.get_all_by_label("Install").last().unwrap().click();
        wait_for(&mut harness, |app| {
            app.tasks.jobs.first().is_some_and(|job| !job.is_running())
        });

        let job = &harness.state().tasks.jobs[0];
        assert_eq!(job.status, JobStatus::Succeeded);
        assert!(
            job.log_text().contains("installed gamma"),
            "{}",
            job.log_text()
        );
    }

    #[test]
    fn settings_are_saved_to_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut harness = harness(&path);
        open(&mut harness, View::Settings);
        harness.get_by_label("Appearance").click();
        harness.run_steps(2);
        harness.get_by_label("Daylight").click();
        harness.run_steps(2);
        harness.get_by_label("You have unsaved changes");
        harness.get_by_label("Save").click();
        harness.run_steps(2);

        let saved = Config::load(&path).unwrap();
        assert_eq!(saved.ui.preset, Preset::Daylight);
        assert_eq!(saved.custom, fake_config().custom);
        harness.get_by_label_contains("All changes saved");
    }

    #[test]
    fn preferred_sources_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut harness = harness(&path);
        harness.set_size(egui::vec2(1200.0, 2000.0));
        open(&mut harness, View::Settings);
        harness.get_by_label("Sources").click();
        harness.run_steps(2);
        harness.get_by_label_contains("Add a source").click();
        harness.run_steps(2);
        harness
            .get_all_by_label("Fake Source")
            .last()
            .unwrap()
            .click();
        harness.run_steps(2);
        harness.get_by_label("Save").click();
        harness.run_steps(2);
        let saved = Config::load(&path).unwrap();
        assert_eq!(saved.install.prefer, ["fake"]);
    }

    #[test]
    fn running_task_blocks_new_ones_and_stops_on_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let mut harness = harness(&dir.path().join("config.toml"));
        wait_for(&mut harness, |app| {
            !app.any_loading(OpKind::Installed) && !app.any_loading(OpKind::Updates)
        });
        harness
            .get_by_label(&format!("{}  Update", super::icons::UPGRADE))
            .click();
        harness.run_steps(6);
        harness.get_all_by_label("Update").last().unwrap().click();
        wait_for(&mut harness, |app| {
            app.tasks
                .jobs
                .first()
                .is_some_and(|job| job.log_text().contains("upgrading"))
        });

        open(&mut harness, View::Installed);
        harness.get_all_by_label("Remove").next().unwrap().click();
        harness.run_steps(2);
        harness.get_by_label("Wait for the running task to finish first");

        open(&mut harness, View::Activity);
        harness.get_by_label("Stop…").click();
        harness.run_steps(2);
        harness.get_by_label("Stop anyway").click();
        wait_for(&mut harness, |app| {
            app.tasks.jobs.first().is_some_and(|job| !job.is_running())
        });
        assert_eq!(harness.state().tasks.jobs[0].status, JobStatus::Cancelled);
    }

    fn next(harness: &mut Harness<'_, App>, title: &str) {
        harness.get_by_label("Continue").click();
        harness.run_steps(2);
        harness.get_by_label(title);
    }

    #[test]
    fn setup_guide_saves_choices_at_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut harness = harness(&path);
        harness.state_mut().start_setup();
        harness.run_steps(2);
        harness.get_by_label("Welcome to upgr");
        harness.get_by_label("Daylight").click();
        harness.run_steps(2);

        next(&mut harness, "Your package sources");
        harness.get_by_label_contains("upgr found 1 package source");
        next(&mut harness, "Administrator access");
        harness
            .get(
                By::new()
                    .role(egui::accesskit::Role::RadioButton)
                    .label("None"),
            )
            .click_accesskit();
        harness.run_steps(2);
        next(&mut harness, "Checking for updates");
        harness.get_by_label("Back").click();
        harness.run_steps(2);
        harness.get_by_label("Administrator access");
        next(&mut harness, "Checking for updates");
        next(&mut harness, "You're all set");
        assert!(!path.exists(), "nothing is written before the last step");

        harness.get_by_label("Start using upgr").click();
        harness.run_steps(2);
        assert_eq!(harness.state().setup, None);
        let saved = Config::load(&path).unwrap();
        assert_eq!(saved.ui.preset, Preset::Daylight);
        assert_eq!(saved.general.escalation, Escalation::None);
        assert_eq!(saved.custom, fake_config().custom);
    }

    #[test]
    fn skipping_setup_saves_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut harness = harness(&path);
        harness.state_mut().start_setup();
        harness.run_steps(2);
        harness.get_by_label("Daylight").click();
        harness.run_steps(2);
        harness.get_by_label("Skip setup").click();
        harness.run_steps(2);

        assert_eq!(harness.state().setup, None);
        let saved = Config::load(&path).unwrap();
        assert_eq!(
            saved,
            fake_config(),
            "skipping discards choices made so far"
        );
    }

    fn source(id: &str, commands: &[(OpKind, &str)]) -> CustomManagerConfig {
        CustomManagerConfig {
            id: id.into(),
            name: format!("Source {id}"),
            commands: commands
                .iter()
                .map(|(kind, command)| (*kind, (*command).to_owned()))
                .collect(),
            ..CustomManagerConfig::default()
        }
    }

    #[test]
    fn failed_sources_are_explained_per_step() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            custom: vec![
                source("good", &[(OpKind::Upgrade, "echo 'all fine'")]),
                source(
                    "locked",
                    &[(
                        OpKind::Upgrade,
                        &failing_script("error: could not lock database: File exists"),
                    )],
                ),
            ],
            ..Config::default()
        };
        let mut harness = harness_with(&dir.path().join("config.toml"), config);
        harness
            .get_by_label(&format!("{}  Update everything", super::icons::UPGRADE))
            .click();
        harness.run_steps(6);
        harness.get_all_by_label("Update").last().unwrap().click();
        wait_for(&mut harness, |app| {
            app.tasks.jobs.first().is_some_and(|job| !job.is_running())
        });
        assert_eq!(harness.state().tasks.jobs[0].status, JobStatus::Failed);
        harness.get_by_label_contains("1 of 2 sources had problems");

        harness.get_by_label("See what happened").click();
        harness.run_steps(3);
        assert_eq!(harness.state().view, View::Activity);
        assert_eq!(harness.state().tasks.selected_step, Some(1));
        let summary = "Another program is already changing packages";
        assert_eq!(
            harness.get_all_by_label(summary).count(),
            2,
            "step row and detail"
        );
        harness.get_by_label_contains("Wait for other updates");

        harness
            .get_all_by_label("Source good")
            .next()
            .unwrap()
            .click();
        harness.run_steps(2);
        harness.get_by_label("all fine");
    }

    /// Adds a source of the given kind from the New menu on the Custom sources tab.
    fn new_source(harness: &mut Harness<'_, App>, kind: &str) {
        harness.get_by_label("Custom sources").click();
        harness.run_steps(2);
        harness.get_by_label_contains("New source").click();
        harness.run_steps(2);
        harness.get_by_label_contains(kind).click();
        harness.run_steps(3);
    }

    #[test]
    fn custom_sources_tab_offers_every_kind_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            custom: Vec::new(),
            ..fake_config()
        };
        let mut harness = harness_with(&dir.path().join("config.toml"), config);
        open(&mut harness, View::Settings);
        harness.get_by_label("Custom sources").click();
        harness.run_steps(2);
        harness.get_by_label("No custom sources yet");
        harness
            .get_all_by_label(&format!("{}  Add", super::icons::ADD))
            .nth(1)
            .unwrap()
            .click();
        harness.run_steps(3);
        assert_eq!(harness.state().draft.git.len(), 1);
        assert_eq!(
            harness.state().settings_page.selected,
            Some(OwnSource::Repo(0))
        );
        harness
            .get_by_label(&format!("{}  Remove", super::icons::DELETE))
            .click();
        harness.run_steps(3);
        assert_eq!(harness.state().draft.git, []);
        harness.get_by_label("No custom sources yet");
    }

    #[test]
    fn custom_sources_can_be_tried_before_saving() {
        let dir = tempfile::tempdir().unwrap();
        let mut harness = harness(&dir.path().join("config.toml"));
        harness.get_by_label_contains("Add a source").click();
        harness.run_steps(3);
        assert_eq!(harness.state().view, View::Settings);
        assert_eq!(harness.state().draft.custom.len(), 2);
        assert_eq!(
            harness.state().settings_page.selected,
            Some(OwnSource::Custom(1))
        );

        harness.state_mut().draft.custom[1]
            .commands
            .insert(OpKind::Installed, "echo 'one 1.0'; echo 'two 2.0'".into());
        harness.run_steps(2);
        harness
            .get_by_label(&format!("{}  Run", super::icons::RUN))
            .click_accesskit();
        wait_for(&mut harness, |app| {
            app.settings_page
                .preview
                .as_ref()
                .is_some_and(|p| p.result.is_some())
        });
        harness.get_by_label(&format!("{} Read 2 packages", super::icons::OK));
        harness.get_by_label("two");
        harness.get_by_label("You have unsaved changes");
    }

    #[test]
    fn repositories_built_from_source_are_adopted_and_saved() {
        if crate::exec::which("git").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let checkout = dir.path().join("tool");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::write(checkout.join("Cargo.toml"), "").unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c"])
                .args(["commit.gpgsign=false"])
                .args(args)
                .current_dir(&checkout)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap()
                .status;
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "--quiet"]);
        git(&["add", "Cargo.toml"]);
        git(&["commit", "--quiet", "-m", "first"]);

        let mut harness = harness(&path);
        open(&mut harness, View::Settings);
        new_source(&mut harness, "Built from source");
        assert_eq!(harness.state().draft.git.len(), 1);
        harness.get_by_label_contains("give a url to clone from");

        let repo = &mut harness.state_mut().draft.git[0];
        repo.name = "tool".into();
        repo.dir = checkout.to_string_lossy().into_owned();
        harness.run_steps(2);
        harness
            .get_by_label(&format!(
                "{}  Suggest steps from its files",
                super::icons::HINT
            ))
            .click_accesskit();
        harness.run_steps(3);
        assert_eq!(
            harness.state().draft.git[0].install,
            "cargo install --locked --path ."
        );
        harness.get_by_label_contains("usual steps for a Cargo project");

        harness
            .get_by_label(&format!("{}  Run", super::icons::RUN))
            .click_accesskit();
        wait_for(&mut harness, |app| {
            app.settings_page
                .preview
                .as_ref()
                .is_some_and(|p| p.result.is_some())
        });
        harness.get_by_label(&format!("{} Read 1 package", super::icons::OK));

        harness.get_by_label("Save").click();
        harness.run_steps(3);
        let saved = Config::load(&path).unwrap();
        assert_eq!(saved.git, harness.state().draft.git);
        assert!(
            harness
                .state()
                .engine
                .manager(crate::manager::git::ID)
                .is_ok()
        );
    }

    #[test]
    fn releases_can_be_tried_and_saved() {
        if crate::exec::which("curl").is_none() || !crate::manager::has_posix_shell() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let os = if cfg!(target_os = "macos") {
            "darwin"
        } else if cfg!(windows) {
            "windows"
        } else {
            "linux"
        };
        let asset = format!("tool-{}-{os}.tar.gz", std::env::consts::ARCH);
        std::fs::write(
            dir.path().join("latest.json"),
            format!(
                r#"{{"tag_name": "v2.1", "assets": [{{"browser_download_url": "file:///x/{asset}"}}]}}"#
            ),
        )
        .unwrap();

        let mut harness = harness(&path);
        open(&mut harness, View::Settings);
        new_source(&mut harness, "From releases");
        harness.get_by_label_contains("give the repo it's released from");

        let entry = &mut harness.state_mut().draft.release[0];
        entry.name = "tool".into();
        entry.api = file_url(&dir.path().join("latest.json"));
        harness.run_steps(2);
        harness
            .get_by_label(&format!("{}  Run", super::icons::RUN))
            .click_accesskit();
        wait_for(&mut harness, |app| {
            app.settings_page
                .preview
                .as_ref()
                .is_some_and(|p| p.result.is_some())
        });
        harness.get_by_label("v2.1");
        harness.get_by_label(&format!("Would download {asset}"));

        harness.get_by_label("Save").click();
        harness.run_steps(3);
        let saved = Config::load(&path).unwrap();
        assert_eq!(saved.release, harness.state().draft.release);
        assert!(
            harness
                .state()
                .engine
                .manager(crate::manager::release::ID)
                .is_ok()
        );
    }

    #[test]
    fn automations_are_built_from_templates_and_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut harness = harness(&path);
        open(&mut harness, View::Automations);
        harness.get_by_label_contains("only run while upgr runs in the background");
        harness.get_by_label("Tell me about new updates");

        harness.state_mut().draft.background.enabled = true;
        harness
            .get_by_label(&format!("{} New automation", super::icons::ADD))
            .click_accesskit();
        harness.run_steps(3);
        harness.get_by_label_contains("Update carefully").click();
        harness.run_steps(3);
        for block in ["WHEN", "FOR", "IF", "THEN"] {
            harness.get_by_label(block);
        }
        harness.get_by_label("Updates include none of");
        let ids: Vec<String> = harness
            .state()
            .draft
            .automations
            .iter()
            .map(|r| r.id.clone())
            .collect();
        assert_eq!(
            ids,
            [
                "check",
                "apps",
                "system",
                "notify-updates",
                "notify-problems"
            ],
            "new rules go before the catch-all"
        );

        harness.get_by_label("Save").click();
        harness.run_steps(3);
        let saved = Config::load(&path).unwrap();
        assert!(saved.background.enabled);
        assert_eq!(saved.automations[2].id, "system");
        // The login item is written on a worker thread after the save.
        let login = dir
            .path()
            .join("autostart")
            .join(crate::service::login::FILE_NAME);
        if crate::service::AVAILABLE {
            wait_for(&mut harness, |_| login.exists());
        } else {
            assert!(!login.exists());
        }
    }

    #[test]
    fn invalid_automations_are_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut harness = harness(&path);
        open(&mut harness, View::Automations);
        harness.state_mut().draft.automations[0].then.clear();
        harness.run_steps(2);
        harness.get_by_label_contains("add at least one step");
        harness.get_by_label("Save").click();
        harness.run_steps(2);
        assert!(!path.exists());
        assert!(harness.state().settings_page.error.is_some());
    }

    #[test]
    fn answers_the_tray_and_reports_tasks() {
        use crate::automation::{Origin, Outcome};
        use crate::service::{Page, Paths, ToDaemon, ToGui, ipc};

        let dir = tempfile::tempdir().unwrap();
        let mut harness = harness(&dir.path().join("config.toml"));
        let paths = Paths::in_dir(dir.path());
        let listener = ipc::bind(&paths.gui_socket()).unwrap().unwrap();
        harness.state_mut().listen(listener);
        let daemon = ipc::bind(&paths.daemon_socket()).unwrap().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        ipc::serve(daemon, move |message: ToDaemon| {
            tx.send(message).ok();
        });
        wait_for(&mut harness, |app| !app.any_loading(OpKind::Updates));

        ipc::send(
            &paths.gui_socket(),
            &ToGui::Show {
                page: Page::Automations,
            },
        )
        .unwrap();
        wait_for(&mut harness, |app| app.view == View::Automations);
        wait_for(&mut harness, |app| app.service.running);

        ipc::send(
            &paths.gui_socket(),
            &ToGui::Review {
                sources: vec!["fake".into()],
            },
        )
        .unwrap();
        wait_for(&mut harness, |app| app.confirm.is_some());
        assert_eq!(harness.state().view, View::Updates);
        harness.get_by_label_contains("echo upgrading");
        harness.state_mut().confirm = None;

        // A task started here is reported to the service when it finishes.
        open(&mut harness, View::Installed);
        harness.get_all_by_label("Remove").next().unwrap().click();
        harness.run_steps(3);
        harness.get_all_by_label("Remove").last().unwrap().click();
        wait_for(&mut harness, |app| {
            app.tasks.jobs.first().is_some_and(|job| !job.is_running())
        });
        let event = rx
            .iter()
            .find_map(|message| match message {
                ToDaemon::Finished { event } => Some(event),
                _ => None,
            })
            .unwrap();
        assert_eq!(event.by, Origin::Me);
        assert_eq!(event.outcome, Outcome::Succeeded);
        assert_eq!(event.sources, ["fake"]);
    }
}
