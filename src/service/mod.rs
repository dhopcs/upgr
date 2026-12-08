//! The background service: `upgr daemon`.
//!
//! The service is a small separate process with no window. It shows a tray
//! icon, checks for updates, runs [automations](crate::automation) and sends
//! desktop notifications. The app's window is a normal process that comes and
//! goes. Closing it leaves the service, and so the tray icon, running. That
//! works the same on X11 and Wayland, and an idle service holds no graphics
//! memory.
//!
//! The two talk over unix sockets in the runtime directory, or named pipes
//! on Windows ([`ipc`]). They
//! share [`State`](crate::automation::State) through a JSON file, and they
//! never run package manager tasks at the same time ([`TaskLock`]).
//!
//! Everything here except the service itself is plain `std`, so the app can
//! start, stop and talk to the service in any build.

pub(crate) mod ipc;
pub(crate) mod login;
mod power;

#[cfg(feature = "background")]
mod daemon;
#[cfg(feature = "background")]
mod notify;
#[cfg(feature = "background")]
mod tray;
#[cfg(feature = "background")]
mod worker;

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(feature = "background")]
pub(crate) use daemon::run;
pub(crate) use ipc::{Page, ToDaemon, ToGui};
pub(crate) use login::LoginItem;
pub(crate) use power::plugged_in;

use crate::config::Config;

/// Whether this build includes the background service.
pub(crate) const AVAILABLE: bool = cfg!(feature = "background");

/// Where the service and the app keep their shared files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Sockets and locks: private to the user, gone after logout.
    pub runtime: PathBuf,
    /// Remembered state and logs of automatic runs.
    pub state: PathBuf,
    /// What starts the service when the user logs in.
    pub login: Option<LoginItem>,
}

impl Paths {
    /// `$XDG_RUNTIME_DIR/upgr` and `$XDG_STATE_HOME/upgr`, or their fallbacks:
    /// on macOS and Windows a directory in the user's own temporary directory, and
    /// the local application data directory.
    pub fn detect() -> Self {
        let runtime = dirs::runtime_dir().map_or_else(fallback_runtime, |dir| dir.join("upgr"));
        let state = dirs::state_dir()
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(|| PathBuf::from(".local/state"))
            .join("upgr");
        Self {
            runtime,
            state,
            login: LoginItem::detect(),
        }
    }

    #[cfg(test)]
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            runtime: dir.join("run"),
            state: dir.join("state"),
            login: Some(LoginItem::in_dir(&dir.join("autostart"))),
        }
    }

    /// The service listens here.
    pub fn daemon_socket(&self) -> PathBuf {
        self.runtime.join("daemon.sock")
    }

    /// The app window listens here.
    pub fn gui_socket(&self) -> PathBuf {
        self.runtime.join("gui.sock")
    }

    /// Held while a package manager task runs.
    pub fn task_lock(&self) -> TaskLock {
        TaskLock {
            path: self.runtime.join("task.lock"),
        }
    }

    /// The service's memory, readable by the app.
    pub fn state_file(&self) -> PathBuf {
        self.state.join("automations.json")
    }

    /// Output of automatic runs.
    pub fn logs(&self) -> PathBuf {
        self.state.join("logs")
    }

    /// The service's own diagnostics.
    pub fn daemon_log(&self) -> PathBuf {
        self.state.join("daemon.log")
    }

    /// Creates the runtime directory, private to the user.
    pub fn ensure_runtime(&self) -> io::Result<()> {
        private_dir(&self.runtime)
    }
}

/// The runtime directory where the system has none: the temporary directory,
/// which is the user's own on macOS and Windows but shared on other systems.
fn fallback_runtime() -> PathBuf {
    let temp = std::env::temp_dir();
    #[cfg(unix)]
    {
        temp.join(format!("upgr-{}", rustix::process::getuid().as_raw()))
    }
    #[cfg(not(unix))]
    {
        temp.join("upgr")
    }
}

/// Creates `dir` and its parents, readable only by the user. On Windows
/// directories take their access rights from the user's profile.
fn private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// A lock shared by every upgr process, so only one task changes the system at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLock {
    path: PathBuf,
}

/// Holds a [`TaskLock`] until dropped.
#[derive(Debug)]
pub struct TaskGuard(#[expect(dead_code, reason = "held only to keep the lock")] File);

impl TaskLock {
    fn open(&self) -> io::Result<File> {
        if let Some(dir) = self.path.parent() {
            private_dir(dir)?;
        }
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.path)
    }

    /// Waits for the lock and takes it.
    pub fn acquire(&self) -> io::Result<TaskGuard> {
        let file = self.open()?;
        file.lock()?;
        Ok(TaskGuard(file))
    }

    /// Whether another task holds the lock right now.
    pub fn is_busy(&self) -> bool {
        self.open().is_ok_and(|file| file.try_lock().is_err())
    }
}

/// Whether the service is running.
pub(crate) fn is_running(paths: &Paths) -> bool {
    ipc::send(&paths.daemon_socket(), &ToDaemon::Ping).is_ok()
}

/// Starts the service as a detached process, unless it is already running.
pub(crate) fn start(paths: &Paths, config_path: &Path) -> io::Result<()> {
    if !AVAILABLE {
        return Err(io::Error::other(
            "this build of upgr has no background service",
        ));
    }
    // Under `cargo test` the current executable is the test runner, not upgr.
    if cfg!(test) || is_running(paths) {
        return Ok(());
    }
    fs::create_dir_all(&paths.state)?;
    let log = File::create(paths.daemon_log())?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("daemon")
        .arg("--config")
        .arg(config_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    detach(&mut command);
    let mut child = command.spawn()?;
    // Reap the child whenever it exits, so it never lingers as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Keeps the service apart from whatever started it: out of the terminal's
/// process group, so Ctrl+C there leaves it alone, and on Windows without a
/// console window of its own.
fn detach(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

/// Asks the service to stop, if it is running.
pub(crate) fn stop(paths: &Paths) {
    ipc::send(&paths.daemon_socket(), &ToDaemon::Quit).ok();
}

/// Applies the background settings after the config was saved: starts or
/// stops the service, tells it to reload and updates the login item.
pub(crate) fn apply(paths: &Paths, config: &Config, config_path: &Path) -> io::Result<()> {
    sync_login(paths.login.as_ref(), config, config_path)?;
    if config.background.enabled && AVAILABLE {
        if ipc::send(&paths.daemon_socket(), &ToDaemon::Reload).is_err() {
            start(paths, config_path)?;
        }
    } else {
        stop(paths);
    }
    Ok(())
}

/// Adds or removes the login item to match the config.
pub(crate) fn sync_login(
    login: Option<&LoginItem>,
    config: &Config,
    config_path: &Path,
) -> io::Result<()> {
    let wanted = AVAILABLE && config.background.enabled && config.background.start_at_login;
    let Some(login) = login else {
        return if wanted {
            Err(io::Error::other(
                "no home directory to keep a login item in",
            ))
        } else {
            Ok(())
        };
    };
    let exe = std::env::current_exe()?;
    let config_path = (config_path != Config::default_path()).then_some(config_path);
    login.sync(wanted, &exe, config_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_is_exclusive_across_handles() {
        let dir = tempfile::tempdir().unwrap();
        let lock = Paths::in_dir(dir.path()).task_lock();
        assert!(!lock.is_busy());
        let guard = lock.acquire().unwrap();
        assert!(lock.is_busy());
        drop(guard);
        // Not `!is_busy()`: a child that another test forks keeps the lock
        // until it execs, which acquire waits out.
        lock.acquire().unwrap();
    }

    #[test]
    fn login_item_follows_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let login = LoginItem::in_dir(dir.path());
        let file = dir.path().join(login::FILE_NAME);
        let mut config = Config::default();
        let path = dir.path().join("my config.toml");
        sync_login(Some(&login), &config, &path).unwrap();
        assert!(!file.exists());
        config.background.enabled = true;
        sync_login(Some(&login), &config, &path).unwrap();
        if AVAILABLE {
            let entry = fs::read_to_string(&file).unwrap();
            assert!(entry.contains("my config.toml"), "{entry}");
        } else {
            assert!(!file.exists(), "no service to start");
        }
        config.background.start_at_login = false;
        sync_login(Some(&login), &config, &path).unwrap();
        assert!(!file.exists());
    }
}
