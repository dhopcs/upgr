//! Desktop notifications, with buttons that bring up the app.
//!
//! Windows shows buttons and reports clicks like the freedesktop servers do.
//! macOS notifications carry no buttons here, and clicking one opens the app
//! bundle, which shows the window.

#[cfg(windows)]
use std::path::Path;
use std::sync::mpsc::Sender;
use std::thread;

use notify_rust::{Notification, Timeout};

use super::Paths;
use super::daemon::Event;
use crate::automation::{Note, NoteAction};

/// Makes notifications appear as upgr's, before the first is shown.
pub(super) fn init(paths: &Paths) {
    #[cfg(windows)]
    if let Err(err) = register_app_id(&paths.state) {
        tracing::warn!("notifications may show as from PowerShell: {err}");
    }
    #[cfg(target_os = "macos")]
    {
        let _ = paths;
        // Fails outside the app bundle; they then show as from the terminal.
        if let Err(err) = notify_rust::set_application(super::login::BUNDLE_ID) {
            tracing::debug!("notifications show as from another app: {err}");
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = paths;
}

/// Gives Windows a name and an icon for upgr's notifications. An app
/// without a package is known by its `AppUserModelID`, which the Start menu
/// shortcut also carries.
#[cfg(windows)]
fn register_app_id(state: &Path) -> std::io::Result<()> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let icon = state.join("upgr.png");
    std::fs::create_dir_all(state)?;
    std::fs::write(
        &icon,
        crate::icon::png(256, crate::icon::Style::App { badge: false }),
    )?;
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(format!(
        r"Software\Classes\AppUserModelId\{}",
        super::login::BUNDLE_ID
    ))?;
    key.set_value("DisplayName", &"upgr")?;
    key.set_value("IconUri", &icon.to_string_lossy().into_owned())
}

/// Shows `note`; clicks come back to the service loop as events.
pub(super) fn show(note: &Note, events: &Sender<Event>) {
    let mut notification = Notification::new();
    notification
        .appname("upgr")
        .summary(&note.title)
        .body(&note.body)
        .icon("system-software-update")
        .timeout(if note.urgent {
            Timeout::Never
        } else {
            Timeout::Default
        });
    #[cfg(not(target_os = "macos"))]
    notification.urgency(if note.urgent {
        notify_rust::Urgency::Critical
    } else {
        notify_rust::Urgency::Normal
    });
    #[cfg(windows)]
    notification.app_id(super::login::BUNDLE_ID);
    #[cfg(not(target_os = "macos"))]
    {
        notification.action("default", note.click.label());
        for (index, button) in note.buttons.iter().enumerate() {
            notification.action(&format!("button-{index}"), button.label());
        }
    }
    let click = note.click.clone();
    let buttons = note.buttons.clone();
    let events = events.clone();
    // Showing waits for the notification server, and on macOS for the system.
    thread::spawn(move || {
        let handle = match notification.show() {
            Ok(handle) => handle,
            Err(err) => {
                tracing::warn!("could not show a notification: {err}");
                return;
            }
        };
        let choose = |action: &str| {
            let chosen = match action {
                "default" => Some(click),
                other => other
                    .strip_prefix("button-")
                    .and_then(|index| index.parse::<usize>().ok())
                    .and_then(|index| buttons.get(index).cloned()),
            };
            if let Some(chosen) = chosen {
                events.send(Event::Note(chosen)).ok();
            }
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        handle.wait_for_action(choose);
        // A click on the toast itself has no action name on Windows.
        #[cfg(windows)]
        handle
            .wait_for_response(
                |response: &notify_rust::NotificationResponse| match response {
                    notify_rust::NotificationResponse::Default => choose("default"),
                    notify_rust::NotificationResponse::Action(action) => choose(action),
                    _ => {}
                },
            )
            .ok();
        #[cfg(target_os = "macos")]
        {
            let _ = (handle, choose);
        }
    });
}

impl NoteAction {
    /// What the app should do when this is clicked.
    pub(super) fn message(self) -> super::ToGui {
        use super::{Page, ToGui};
        match self {
            Self::ShowUpdates => ToGui::Show {
                page: Page::Updates,
            },
            Self::ShowAutomations => ToGui::Show {
                page: Page::Automations,
            },
            Self::ShowActivity => ToGui::Show {
                page: Page::Activity,
            },
            Self::Review(sources) => ToGui::Review { sources },
        }
    }
}
