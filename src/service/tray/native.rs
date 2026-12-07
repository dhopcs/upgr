//! The tray in the Windows notification area or the macOS menu bar.
//!
//! Both need the tray icon to live on a thread running the platform's event
//! loop, and macOS insists on the main thread. So [`run`] runs a winit event
//! loop there and the service loop on another thread, which talks to the
//! tray by posting [`Request`]s to the event loop.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;

use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

use super::{Command, Entry, Status, menu};
use crate::icon::{self, Style};
use crate::service::daemon::Event;

/// Tray icon pixels; the platforms scale it to the panel.
const SIZE: u32 = 64;

/// What the service thread asks of the event loop, and what the tray reports back.
#[derive(Debug)]
pub(in crate::service) enum Request {
    Show(Status, Sender<Event>),
    Status(Status),
    Hide,
    /// A menu item was chosen, by id.
    Menu(String),
    /// The icon itself was clicked.
    Clicked,
    /// The service loop has finished.
    Exit,
}

/// A way to reach the event loop from the service thread.
#[derive(Debug, Clone)]
pub(in crate::service) struct Host(EventLoopProxy<Request>);

/// A shown tray icon.
pub(in crate::service) struct Handle(EventLoopProxy<Request>);

impl Handle {
    pub(in crate::service) fn update(&self, status: Status) {
        self.0.send_event(Request::Status(status)).ok();
    }

    pub(in crate::service) fn shutdown(self) {
        self.0.send_event(Request::Hide).ok();
    }
}

/// Shows the tray icon. Failures are logged on the event loop's thread, and
/// the service keeps running without an icon.
pub(in crate::service) fn spawn(
    host: &Host,
    events: Sender<Event>,
    status: Status,
) -> Option<Handle> {
    host.0.send_event(Request::Show(status, events)).ok()?;
    Some(Handle(host.0.clone()))
}

/// Runs the platform event loop here and the service loop `body` on another
/// thread, until `body` returns.
pub(in crate::service) fn run(body: impl FnOnce(Host) + Send + 'static) -> anyhow::Result<()> {
    let mut builder = EventLoop::<Request>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        // A menu bar item without a Dock icon or an app menu.
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_default_menu(false);
    }
    let event_loop = builder.build()?;
    event_loop.set_control_flow(ControlFlow::Wait);

    let menu_proxy = Mutex::new(event_loop.create_proxy());
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        if let Ok(proxy) = menu_proxy.lock() {
            proxy.send_event(Request::Menu(event.id.0)).ok();
        }
    })));
    let click_proxy = Mutex::new(event_loop.create_proxy());
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        let left_click = matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        );
        if left_click && let Ok(proxy) = click_proxy.lock() {
            proxy.send_event(Request::Clicked).ok();
        }
    }));

    let host = Host(event_loop.create_proxy());
    let finished = Finished(event_loop.create_proxy());
    thread::Builder::new()
        .name("service".into())
        .spawn(move || {
            // Dropped when `body` returns or panics, ending the event loop either way.
            let _finished = finished;
            body(host);
        })?;
    event_loop.run_app(&mut Tray::default())?;
    Ok(())
}

/// Ends the event loop when dropped.
struct Finished(EventLoopProxy<Request>);

impl Drop for Finished {
    fn drop(&mut self) {
        self.0.send_event(Request::Exit).ok();
    }
}

#[derive(Default)]
struct Tray {
    icon: Option<TrayIcon>,
    status: Status,
    events: Option<Sender<Event>>,
}

impl Tray {
    fn show(&mut self) {
        let builder = TrayIconBuilder::new()
            .with_id("upgr")
            .with_tooltip(self.status.tooltip())
            .with_menu(Box::new(build_menu(&self.status)))
            // Windows convention: left click opens, right click shows the menu.
            // In the macOS menu bar, a click always shows the menu.
            .with_menu_on_left_click(cfg!(target_os = "macos"));
        // macOS tints a template icon to suit the menu bar.
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(tray_icon(&self.status));
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(tray_icon(&self.status));
        let built = builder.build();
        match built {
            Ok(icon) => self.icon = Some(icon),
            Err(err) => tracing::warn!("no tray icon: {err}"),
        }
    }

    fn refresh(&self) {
        let Some(tray) = &self.icon else { return };
        tray.set_menu(Some(Box::new(build_menu(&self.status))));
        tray.set_tooltip(Some(self.status.tooltip())).ok();
        let icon = Some(tray_icon(&self.status));
        #[cfg(target_os = "macos")]
        tray.set_icon_templated(icon).ok();
        #[cfg(not(target_os = "macos"))]
        tray.set_icon(icon).ok();
    }

    fn choose(&self, command: Command) {
        if let Some(events) = &self.events {
            events.send(command.event(&self.status)).ok();
        }
    }
}

impl ApplicationHandler<Request> for Tray {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, request: Request) {
        match request {
            Request::Show(status, events) => {
                self.status = status;
                self.events = Some(events);
                if self.icon.is_none() {
                    self.show();
                } else {
                    self.refresh();
                }
            }
            Request::Status(status) => {
                if status != self.status {
                    self.status = status;
                    self.refresh();
                }
            }
            Request::Hide => self.icon = None,
            Request::Menu(id) => {
                if let Some(command) = Command::ALL.into_iter().find(|c| c.id() == id) {
                    self.choose(command);
                }
            }
            Request::Clicked => {
                if self.icon.is_some() && !cfg!(target_os = "macos") {
                    self.choose(Command::Open);
                }
            }
            Request::Exit => {
                self.icon = None;
                event_loop.exit();
            }
        }
    }
}

fn tray_icon(status: &Status) -> tray_icon::Icon {
    let badge = status.updates > 0;
    // macOS tints template images itself; Windows shows the colored icon.
    let style = if cfg!(target_os = "macos") {
        Style::Glyph {
            color: 0x00_00_00,
            badge,
        }
    } else {
        Style::App { badge }
    };
    tray_icon::Icon::from_rgba(icon::rgba(SIZE, style), SIZE, SIZE)
        .expect("the icon's buffer matches its size")
}

fn build_menu(status: &Status) -> Menu {
    // `&` marks a keyboard shortcut in menu labels.
    let text = |label: &str| label.replace('&', "&&");
    let items: Vec<Box<dyn IsMenuItem>> = menu(status)
        .into_iter()
        .map(|entry| -> Box<dyn IsMenuItem> {
            match entry {
                Entry::Separator => Box::new(PredefinedMenuItem::separator()),
                Entry::Label(label) => Box::new(MenuItem::new(text(&label), false, None)),
                Entry::Item {
                    label,
                    enabled,
                    command,
                    checked: None,
                } => Box::new(MenuItem::with_id(command.id(), text(&label), enabled, None)),
                Entry::Item {
                    label,
                    enabled,
                    command,
                    checked: Some(checked),
                } => Box::new(CheckMenuItem::with_id(
                    command.id(),
                    text(&label),
                    enabled,
                    checked,
                    None,
                )),
            }
        })
        .collect();
    let menu = Menu::new();
    for item in &items {
        if let Err(err) = menu.append(item.as_ref()) {
            tracing::warn!("could not build the tray menu: {err}");
        }
    }
    menu
}
