//! The tray as a freedesktop `StatusNotifierItem`, for Linux and the BSDs.

use std::sync::mpsc::Sender;

use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{MenuItem, ToolTip};

use super::{Command, Entry, Status, menu};
use crate::service::daemon::Event;

/// Nothing is needed from the main thread: ksni serves D-Bus from its own.
#[derive(Debug, Clone)]
pub(in crate::service) struct Host;

/// Runs the service loop `body` on this thread.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the same as the native tray's `run`"
)]
pub(in crate::service) fn run(body: impl FnOnce(Host) + Send + 'static) -> anyhow::Result<()> {
    body(Host);
    Ok(())
}

/// A shown tray icon.
pub(in crate::service) struct Handle(ksni::blocking::Handle<Tray>);

impl Handle {
    pub(in crate::service) fn update(&self, status: Status) {
        self.0.update(|tray| tray.status = status);
    }

    pub(in crate::service) fn shutdown(self) {
        self.0.shutdown().wait();
    }
}

/// Shows the tray icon. Returns `None` when there is no tray to show it in;
/// the service keeps running without it.
pub(in crate::service) fn spawn(
    _host: &Host,
    events: Sender<Event>,
    status: Status,
) -> Option<Handle> {
    let tray = Tray { events, status };
    // The panel may start after the service at login, so wait for it rather than failing.
    match tray.assume_sni_available(true).spawn() {
        Ok(handle) => Some(Handle(handle)),
        Err(err) => {
            tracing::warn!("no tray icon: {err}");
            None
        }
    }
}

pub(in crate::service) struct Tray {
    events: Sender<Event>,
    status: Status,
}

impl Tray {
    fn choose(&self, command: Command) {
        self.events.send(command.event(&self.status)).ok();
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "upgr".into()
    }

    fn title(&self) -> String {
        "upgr".into()
    }

    fn icon_name(&self) -> String {
        if self.status.updates > 0 {
            "software-update-available".into()
        } else {
            "system-software-update".into()
        }
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "upgr".into(),
            description: self.status.tooltip(),
            ..ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.choose(Command::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        menu(&self.status)
            .into_iter()
            .map(|entry| match entry {
                Entry::Separator => MenuItem::Separator,
                Entry::Label(label) => StandardItem {
                    label,
                    enabled: false,
                    ..StandardItem::default()
                }
                .into(),
                Entry::Item {
                    label,
                    enabled,
                    command,
                    checked: None,
                } => StandardItem {
                    label,
                    enabled,
                    activate: Box::new(move |tray: &mut Self| tray.choose(command)),
                    ..StandardItem::default()
                }
                .into(),
                Entry::Item {
                    label,
                    enabled,
                    command,
                    checked: Some(checked),
                } => CheckmarkItem {
                    label,
                    enabled,
                    checked,
                    activate: Box::new(move |tray: &mut Self| tray.choose(command)),
                    ..CheckmarkItem::default()
                }
                .into(),
            })
            .collect()
    }
}
