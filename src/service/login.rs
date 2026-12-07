//! Starting the background service when the user logs in.
//!
//! Each system has its own place for that:
//!
//! - Linux and the BSDs: a desktop entry in `~/.config/autostart`.
//! - macOS: a launch agent in `~/Library/LaunchAgents`, loaded at login.
//! - Windows: a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`,
//!   which also lists it under Settings › Apps › Startup.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The launch agent's label, and the app's bundle identifier.
pub(crate) const BUNDLE_ID: &str = "org.dhopcs.upgr";

/// Where the login item lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginItem {
    /// A file: a desktop entry or launch agent, or on Windows, in tests, the
    /// command line the registry value would hold.
    File(PathBuf),
    /// The current user's `Run` key.
    #[cfg(windows)]
    RunKey,
}

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const VALUE: &str = "upgr";

/// The login item's file name inside the directory it is kept in.
#[cfg(any(not(windows), test))]
pub(crate) const FILE_NAME: &str = if cfg!(target_os = "macos") {
    "org.dhopcs.upgr.plist"
} else if cfg!(windows) {
    "upgr-login.txt"
} else {
    "upgr.desktop"
};

impl LoginItem {
    /// The user's own login item, if they have a home directory to keep it in.
    #[cfg_attr(
        windows,
        expect(clippy::unnecessary_wraps, reason = "Windows needs no directory")
    )]
    pub fn detect() -> Option<Self> {
        #[cfg(windows)]
        {
            Some(Self::RunKey)
        }
        #[cfg(not(windows))]
        {
            let dir = if cfg!(target_os = "macos") {
                dirs::home_dir()?.join("Library/LaunchAgents")
            } else {
                dirs::config_dir()?.join("autostart")
            };
            Some(Self::File(dir.join(FILE_NAME)))
        }
    }

    /// A login item kept as a file in `dir`, for tests.
    #[cfg(test)]
    pub fn in_dir(dir: &Path) -> Self {
        Self::File(dir.join(FILE_NAME))
    }

    /// Adds the login item, starting `exe daemon` with `config` (the default
    /// config when `None`), or removes it unless `wanted`.
    pub fn sync(&self, wanted: bool, exe: &Path, config: Option<&Path>) -> io::Result<()> {
        let entry = wanted.then(|| entry(&launcher(exe), config));
        match self {
            Self::File(path) => sync_file(path, entry.as_deref()),
            #[cfg(windows)]
            Self::RunKey => sync_run_key(entry.as_deref()),
        }
    }
}

fn sync_file(path: &Path, entry: Option<&str>) -> io::Result<()> {
    let Some(entry) = entry else {
        return match fs::remove_file(path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        };
    };
    if fs::read_to_string(path).is_ok_and(|current| current == entry) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    crate::config::write_atomic(path, entry.as_bytes()).map_err(io::Error::other)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

#[cfg(windows)]
fn sync_run_key(entry: Option<&str>) -> io::Result<()> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    match entry {
        Some(command) => {
            if key
                .get_value::<String, _>(VALUE)
                .is_ok_and(|current| current == command)
            {
                return Ok(());
            }
            key.set_value(VALUE, &command)
        }
        None => match key.delete_value(VALUE) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        },
    }
}

/// On Windows, the windowless launcher next to `exe` when there is one, so
/// logging in doesn't flash a console window.
fn launcher(exe: &Path) -> PathBuf {
    if cfg!(windows) {
        let windowless = exe.with_file_name("upgrw.exe");
        if windowless.is_file() {
            return windowless;
        }
    }
    exe.to_path_buf()
}

/// The login item's contents for this system.
fn entry(exe: &Path, config: Option<&Path>) -> String {
    let exe = exe.to_string_lossy();
    let config = config.map(|path| path.to_string_lossy());
    if cfg!(target_os = "macos") {
        launch_agent(&exe, config.as_deref())
    } else if cfg!(windows) {
        command_line(&exe, config.as_deref())
    } else {
        desktop_entry(&exe, config.as_deref())
    }
}

/// A desktop entry that starts the service at login.
fn desktop_entry(exe: &str, config: Option<&str>) -> String {
    let quote = |arg: &str| {
        let escaped = arg
            .replace('\\', "\\\\\\\\")
            .replace('"', "\\\\\"")
            .replace('`', "\\\\`")
            .replace('$', "\\\\$");
        format!("\"{escaped}\"")
    };
    let mut exec = format!("{} daemon", quote(exe));
    if let Some(config) = config {
        exec.push_str(" --config ");
        exec.push_str(&quote(config));
    }
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=upgr\n\
         Comment=Keeps upgr in the tray: update checks, notifications and automations\n\
         Exec={exec}\n\
         Icon=system-software-update\n\
         Terminal=false\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// A launch agent that starts the service at login, in the user's GUI
/// session, and leaves it alone after it quits.
fn launch_agent(exe: &str, config: Option<&str>) -> String {
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut args = vec![escape(exe), "daemon".to_owned()];
    if let Some(config) = config {
        args.push("--config".to_owned());
        args.push(escape(config));
    }
    let args = args
        .iter()
        .map(|arg| format!("\n    <string>{arg}</string>"))
        .collect::<Vec<_>>()
        .concat();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n  \
         <key>Label</key>\n  <string>{BUNDLE_ID}</string>\n  \
         <key>ProgramArguments</key>\n  <array>{args}\n  </array>\n  \
         <key>RunAtLoad</key>\n  <true/>\n  \
         <key>LimitLoadToSessionType</key>\n  <string>Aqua</string>\n  \
         <key>ProcessType</key>\n  <string>Interactive</string>\n\
         </dict>\n\
         </plist>\n"
    )
}

/// A Windows command line. Paths there can't contain quotes, so quoting
/// each argument is enough.
fn command_line(exe: &str, config: Option<&str>) -> String {
    match config {
        Some(config) => format!("\"{exe}\" daemon --config \"{config}\""),
        None => format!("\"{exe}\" daemon"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_follows_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let item = LoginItem::in_dir(&dir.path().join("autostart"));
        let file = dir.path().join("autostart").join(FILE_NAME);
        let exe = Path::new("/opt/upgr/upgr");
        item.sync(false, exe, None).unwrap();
        assert!(!file.exists());
        item.sync(true, exe, Some(Path::new("/c/my config.toml")))
            .unwrap();
        let entry = fs::read_to_string(&file).unwrap();
        assert!(entry.contains("daemon"), "{entry}");
        assert!(entry.contains("my config.toml"), "{entry}");
        item.sync(false, exe, None).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn desktop_entry_quotes_paths() {
        let entry = desktop_entry("/opt/my apps/upgr", Some("/c/$x.toml"));
        assert!(
            entry.contains(r#"Exec="/opt/my apps/upgr" daemon --config "/c/\\$x.toml""#),
            "{entry}"
        );
        assert!(desktop_entry("/bin/upgr", None).contains("Exec=\"/bin/upgr\" daemon\n"));
    }

    #[test]
    fn launch_agent_lists_arguments() {
        let agent = launch_agent(
            "/Applications/upgr.app/Contents/MacOS/upgr",
            Some("/a&b.toml"),
        );
        assert!(agent.contains("<string>org.dhopcs.upgr</string>"));
        assert!(
            agent.contains(
                "<array>\n    <string>/Applications/upgr.app/Contents/MacOS/upgr</string>\n    \
             <string>daemon</string>\n    <string>--config</string>\n    \
             <string>/a&amp;b.toml</string>\n  </array>"
            ),
            "{agent}"
        );
        assert!(agent.contains("<key>RunAtLoad</key>\n  <true/>"));
    }

    #[test]
    fn command_line_quotes_paths() {
        assert_eq!(
            command_line(r"C:\Program Files\upgr\bin\upgrw.exe", Some(r"D:\cfg.toml")),
            r#""C:\Program Files\upgr\bin\upgrw.exe" daemon --config "D:\cfg.toml""#
        );
    }
}
