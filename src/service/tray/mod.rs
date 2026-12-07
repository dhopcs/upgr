//! The tray icon and its menu.
//!
//! What the tray says and offers is decided here, once: [`Status`] is what
//! it shows and [`menu`] what it offers. Two backends draw it:
//!
//! - `sni`: a freedesktop `StatusNotifierItem` over D-Bus (Linux and the
//!   BSDs), served from its own thread.
//! - `native`: the Windows notification area and the macOS menu bar. Those
//!   need an event loop on the process's main thread, so there the service's
//!   own loop runs on another thread ([`run`]).

#[cfg(not(any(windows, target_os = "macos")))]
mod sni;
#[cfg(not(any(windows, target_os = "macos")))]
pub(super) use sni::{Handle, Host, run, spawn};

#[cfg(any(windows, target_os = "macos"))]
mod native;
#[cfg(any(windows, target_os = "macos"))]
pub(super) use native::{Handle, Host, run, spawn};

use jiff::Timestamp;

use super::daemon::Event;
use super::{Page, ToDaemon};
use crate::human::plural;

/// What the tray shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Status {
    /// Pending updates at the last check.
    pub(super) updates: usize,
    pub(super) last_check: Option<Timestamp>,
    /// The automation running now.
    pub(super) busy: Option<String>,
    pub(super) paused: bool,
    /// Waiting for a task to finish before quitting.
    pub(super) quitting: bool,
}

impl Status {
    pub(super) fn headline(&self) -> String {
        if self.quitting {
            return "Stopping after the current task…".into();
        }
        if let Some(busy) = &self.busy {
            return format!("Running: {busy}…");
        }
        match (self.updates, self.last_check) {
            (_, None) => "Updates not checked yet".into(),
            (0, Some(_)) => "Everything is up to date".into(),
            (n, Some(_)) => format!("{} available", plural(n, "update")),
        }
    }

    /// The tooltip: the headline, and whether automations are paused.
    pub(super) fn tooltip(&self) -> String {
        let mut text = self.headline();
        if self.paused {
            text.push_str("\nAutomations are paused");
        }
        text
    }
}

/// Something the menu can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Open,
    Check,
    Updates,
    Pause,
    Automations,
    Quit,
}

// The freedesktop menu calls back with the command itself; the native menus
// report the id of the item chosen.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
impl Command {
    /// Every command, for backends that look them up by name.
    pub(super) const ALL: [Self; 6] = [
        Self::Open,
        Self::Check,
        Self::Updates,
        Self::Pause,
        Self::Automations,
        Self::Quit,
    ];

    /// A stable name, used as a menu item id.
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Check => "check",
            Self::Updates => "updates",
            Self::Pause => "pause",
            Self::Automations => "automations",
            Self::Quit => "quit",
        }
    }

    /// What the service loop should do when this is chosen in `status`.
    pub(super) fn event(self, status: &Status) -> Event {
        match self {
            Self::Open => Event::Open(Page::Current),
            Self::Check => Event::Remote(ToDaemon::Check),
            Self::Updates if status.updates > 0 => Event::Review(Vec::new()),
            Self::Updates => Event::Open(Page::Updates),
            Self::Pause => Event::Remote(ToDaemon::Pause {
                paused: !status.paused,
            }),
            Self::Automations => Event::Open(Page::Automations),
            Self::Quit => Event::Remote(ToDaemon::Quit),
        }
    }
}

/// One line of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Entry {
    /// Text that can't be chosen.
    Label(String),
    Separator,
    Item {
        label: String,
        enabled: bool,
        command: Command,
        /// `Some` for an item with a check mark.
        checked: Option<bool>,
    },
}

/// The menu for `status`, top to bottom.
pub(super) fn menu(status: &Status) -> Vec<Entry> {
    let idle = status.busy.is_none() && !status.quitting;
    let item = |label: &str, enabled: bool, command: Command| Entry::Item {
        label: label.into(),
        enabled,
        command,
        checked: None,
    };
    vec![
        Entry::Label(status.headline()),
        Entry::Separator,
        item("Open upgr", true, Command::Open),
        item("Check for updates now", idle, Command::Check),
        item(
            if status.updates > 0 {
                "Install updates…"
            } else {
                "Show updates"
            },
            true,
            Command::Updates,
        ),
        Entry::Separator,
        Entry::Item {
            label: "Pause automations".into(),
            enabled: true,
            command: Command::Pause,
            checked: Some(status.paused),
        },
        item("Automations…", true, Command::Automations),
        Entry::Separator,
        item("Quit", !status.quitting, Command::Quit),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headline_reflects_state() {
        let mut status = Status::default();
        assert_eq!(status.headline(), "Updates not checked yet");
        status.last_check = Some(Timestamp::UNIX_EPOCH);
        assert_eq!(status.headline(), "Everything is up to date");
        status.updates = 3;
        assert_eq!(status.headline(), "3 updates available");
        status.busy = Some("Keep apps up to date".into());
        assert_eq!(status.headline(), "Running: Keep apps up to date…");
        status.paused = true;
        assert!(status.tooltip().ends_with("\nAutomations are paused"));
    }

    #[test]
    fn menu_follows_the_status() {
        let mut status = Status::default();
        let labels = |status: &Status| {
            menu(status)
                .into_iter()
                .filter_map(|entry| match entry {
                    Entry::Item { label, enabled, .. } => Some((label, enabled)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(labels(&status).contains(&("Show updates".into(), true)));
        assert!(matches!(
            Command::Updates.event(&status),
            Event::Open(Page::Updates)
        ));
        status.updates = 2;
        status.busy = Some("Check".into());
        assert!(labels(&status).contains(&("Install updates…".into(), true)));
        assert!(labels(&status).contains(&("Check for updates now".into(), false)));
        assert!(matches!(Command::Updates.event(&status), Event::Review(_)));
        assert!(matches!(
            Command::Pause.event(&status),
            Event::Remote(ToDaemon::Pause { paused: true })
        ));
        for command in Command::ALL {
            assert_eq!(
                Command::ALL
                    .iter()
                    .filter(|c| c.id() == command.id())
                    .count(),
                1
            );
        }
    }
}
