//! Whether the computer runs on mains power, for automations that skip
//! running on battery. Whenever it can't be told, the answer is yes:
//! desktops have no battery, and a failed check shouldn't hold back updates
//! forever.

use std::fs;
use std::path::{Path, PathBuf};
#[cfg(any(windows, target_os = "macos"))]
use std::process::{Command, Stdio};

/// Whether the computer runs on mains power.
pub(crate) fn plugged_in() -> bool {
    #[cfg(target_os = "macos")]
    {
        output("pmset", &["-g", "batt"]).is_none_or(|out| pmset_on_mains(&out))
    }
    #[cfg(windows)]
    {
        // GetSystemPowerStatus, without unsafe code of our own.
        let script = "Add-Type -AssemblyName System.Windows.Forms; \
                      [System.Windows.Forms.SystemInformation]::PowerStatus.PowerLineStatus";
        output(
            "powershell",
            &["-NoProfile", "-NonInteractive", "-Command", script],
        )
        .is_none_or(|out| out.trim() != "Offline")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        sysfs_on_mains(Path::new("/sys/class/power_supply"))
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn output(program: &str, args: &[&str]) -> Option<String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    crate::exec::hide_console(&mut command);
    let output = command.output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Reads `pmset -g batt`, whose first line says where power comes from:
/// `Now drawing from 'AC Power'` or `'Battery Power'`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn pmset_on_mains(out: &str) -> bool {
    !out.lines()
        .next()
        .is_some_and(|line| line.contains("'Battery Power'"))
}

/// Reads the kernel's view of power supplies in `dir`.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn sysfs_on_mains(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    let read = |path: PathBuf| {
        fs::read_to_string(path)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let mut mains = None;
    let mut discharging = false;
    for entry in entries.flatten() {
        let supply = entry.path();
        match read(supply.join("type")).as_str() {
            "Mains" => {
                let online = read(supply.join("online")) == "1";
                mains = Some(mains.unwrap_or(false) || online);
            }
            "Battery" => discharging |= read(supply.join("status")) == "Discharging",
            _ => {}
        }
    }
    mains.unwrap_or(!discharging)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_power_supplies() {
        let dir = tempfile::tempdir().unwrap();
        let supply = |name: &str, files: &[(&str, &str)]| {
            let path = dir.path().join(name);
            fs::create_dir_all(&path).unwrap();
            for (file, value) in files {
                fs::write(path.join(file), format!("{value}\n")).unwrap();
            }
        };
        assert!(sysfs_on_mains(dir.path()), "no supplies: a desktop");
        supply("BAT0", &[("type", "Battery"), ("status", "Discharging")]);
        assert!(!sysfs_on_mains(dir.path()));
        supply("AC", &[("type", "Mains"), ("online", "0")]);
        assert!(!sysfs_on_mains(dir.path()));
        supply("AC", &[("type", "Mains"), ("online", "1")]);
        assert!(sysfs_on_mains(dir.path()));
        assert!(sysfs_on_mains(&dir.path().join("missing")));
    }

    #[test]
    fn reads_pmset() {
        assert!(pmset_on_mains(
            "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t100%; charged; 0:00 remaining\n"
        ));
        assert!(!pmset_on_mains(
            "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t87%; discharging\n"
        ));
        assert!(pmset_on_mains(""), "unknown counts as mains");
    }
}
