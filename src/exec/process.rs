//! What differs between systems in finding, starting and stopping programs.

use std::env;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

/// Finds `program` in `PATH`, or checks it directly if it is a path.
///
/// On Windows a name without an extension also matches the extensions in
/// `PATHEXT`, so `npm` finds `npm.cmd`.
pub(crate) fn which(program: &str) -> Option<PathBuf> {
    let candidates = |base: PathBuf| -> Vec<PathBuf> {
        let mut names = vec![base.clone()];
        if cfg!(windows) && base.extension().is_none() {
            names.extend(extensions().into_iter().map(|ext| {
                let mut name = base.clone().into_os_string();
                name.push(ext);
                PathBuf::from(name)
            }));
        }
        names
    };
    if program.contains('/') || (cfg!(windows) && program.contains('\\')) {
        return candidates(PathBuf::from(program))
            .into_iter()
            .find(|path| is_executable(path));
    }
    let paths = env::var_os("PATH")?;
    env::split_paths(&paths)
        .flat_map(|dir| candidates(dir.join(program)))
        .find(|path| is_executable(path))
}

/// The extensions Windows runs without being told, lower case and with their dot.
fn extensions() -> Vec<OsString> {
    env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
        .split(';')
        .filter(|ext| ext.starts_with('.'))
        .map(|ext| ext.to_ascii_lowercase().into())
        .collect()
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Where to start `program` from: on Windows its full path, because
/// starting a `.cmd` or `.bat` file needs one; elsewhere the name, for the
/// system to look up.
pub(super) fn program_path(program: &str) -> OsString {
    if cfg!(windows)
        && let Some(path) = which(program)
    {
        return path.into_os_string();
    }
    program.into()
}

/// On Windows, starts a console program without showing a console window.
/// The app and the service have no console of their own, so each program
/// they start would otherwise open one. Does nothing elsewhere.
pub(crate) fn hide_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// Starts the command in a process group of its own, so it and whatever it
/// starts can be stopped together.
pub(super) fn own_group(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    // Windows: `stop` ends the process tree instead.
    #[cfg(not(unix))]
    let _ = command;
}

/// How firmly to stop a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Signal {
    /// Ask it to finish up.
    Terminate,
    /// End it now.
    Kill,
}

/// Stops `child` and everything it started. On Unix `Terminate` lets the
/// group clean up first; on Windows, where console programs can't be asked
/// to, both end the process tree.
///
/// Fails when we aren't allowed to, as with a command running as root or
/// as administrator.
pub(super) fn stop(child: &Child, signal: Signal) -> io::Result<()> {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal as Sig, kill_process_group};
        let signal = match signal {
            Signal::Terminate => Sig::TERM,
            Signal::Kill => Sig::KILL,
        };
        kill_process_group(Pid::from_child(child), signal).map_err(io::Error::from)
    }
    #[cfg(not(unix))]
    {
        let _ = signal;
        let mut taskkill = Command::new("taskkill");
        taskkill
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        hide_console(&mut taskkill);
        let status = taskkill.status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("taskkill failed with {status}"),
            ))
        }
    }
}

/// Whether upgr itself runs as root, or on Windows as an elevated administrator.
pub(crate) fn is_root() -> bool {
    #[cfg(unix)]
    {
        rustix::process::geteuid().is_root()
    }
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        static ELEVATED: OnceLock<bool> = OnceLock::new();
        *ELEVATED.get_or_init(|| {
            // The "High Mandatory Level" label is only in elevated tokens.
            let mut whoami = Command::new("whoami");
            whoami.arg("/groups");
            hide_console(&mut whoami);
            whoami
                .output()
                .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("S-1-16-12288"))
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_programs() {
        let shell = if cfg!(windows) { "cmd" } else { "sh" };
        assert!(which(shell).is_some());
        let found = which(shell).unwrap();
        assert!(which(&found.to_string_lossy()).is_some(), "by path");
        assert!(which("definitely-not-a-real-program-42").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_need_no_extension() {
        let cmd = which("cmd").unwrap();
        assert!(
            cmd.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        );
        assert!(Path::new(&program_path("cmd")).is_absolute());
    }

    #[cfg(unix)]
    #[test]
    fn only_executable_files_count() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tool");
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        assert!(which(&file.to_string_lossy()).is_none());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(which(&file.to_string_lossy()).is_some());
        assert_eq!(program_path("sh"), "sh", "looked up by the system");
    }
}
