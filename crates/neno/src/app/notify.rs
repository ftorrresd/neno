//! Desktop notifications for Alerts: the desktop's notification service
//! over D-Bus, spoken natively (`crate::dbus`), on a thread of its own so
//! the event loop never waits for the bus.

use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};

use crate::dbus::{self, Bus, Notify};

/// A notification for the desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopNotification {
    /// Which Session it is about (Host and Session ID): a newer one for the
    /// same Session replaces the one still shown.
    pub key: String,
    /// One line: the Tab and the Host.
    pub summary: String,
    /// What the Session said.
    pub body: String,
}

/// Where a window's desktop notifications go.
pub trait Notifier: Send + Sync {
    /// Shows `notification`. Must not block.
    fn notify(&self, notification: DesktopNotification);
}

/// Shows nothing: a [`super::Core`]'s notifier until it is given one.
pub(crate) struct NoNotifier;

impl Notifier for NoNotifier {
    fn notify(&self, _: DesktopNotification) {}
}

/// The desktop's notification service (`org.freedesktop.Notifications` on
/// the session bus). The bus is reached on a thread started by the first
/// notification, and again after it was lost; a desktop without a session
/// bus or a notification service gets a line on stderr, once.
#[derive(Default)]
pub struct DesktopNotifications {
    sender: OnceLock<Mutex<Option<Sender<DesktopNotification>>>>,
}

impl DesktopNotifications {
    pub fn new() -> DesktopNotifications {
        DesktopNotifications::default()
    }

    fn sender(&self) -> &Mutex<Option<Sender<DesktopNotification>>> {
        self.sender.get_or_init(|| {
            let (sender, receiver) = channel();
            let started = std::thread::Builder::new()
                .name("neno-notify".to_owned())
                .spawn(move || {
                    let mut service = Service::default();
                    while let Ok(notification) = receiver.recv() {
                        service.show(&notification);
                    }
                });
            Mutex::new(started.ok().map(|_| sender))
        })
    }
}

impl Notifier for DesktopNotifications {
    fn notify(&self, notification: DesktopNotification) {
        let sender = self
            .sender()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(sender) = sender.as_ref() {
            let _ = sender.send(notification);
        }
    }
}

/// The notification thread's state.
#[derive(Default)]
struct Service {
    bus: Option<Bus>,
    /// Whether the service reads markup in bodies (then text is escaped).
    markup: bool,
    /// The ID of the notification shown last for each key.
    shown: HashMap<String, u32>,
    /// A failure was reported (only the first is).
    reported: bool,
}

impl Service {
    fn show(&mut self, notification: &DesktopNotification) {
        // One retry: the bus may have dropped an idle connection.
        for _ in 0..2 {
            match self.try_show(notification) {
                Ok(()) => return,
                Err(error) => {
                    self.bus = None;
                    if !self.reported {
                        self.reported = true;
                        eprintln!("neno: cannot show a desktop notification: {error}");
                    }
                }
            }
        }
    }

    fn try_show(&mut self, notification: &DesktopNotification) -> std::io::Result<()> {
        if self.bus.is_none() {
            let mut bus = Bus::session()?;
            self.markup = dbus::capabilities(&mut bus)?
                .iter()
                .any(|c| c == "body-markup");
            self.bus = Some(bus);
        }
        let bus = self.bus.as_mut().expect("connected above");
        let body = if self.markup {
            dbus::escape_markup(&notification.body)
        } else {
            notification.body.clone()
        };
        let id = dbus::notify(
            bus,
            &Notify {
                app_name: "neno".to_owned(),
                replaces_id: self.shown.get(&notification.key).copied().unwrap_or(0),
                summary: notification.summary.clone(),
                body,
            },
        )?;
        self.shown.insert(notification.key.clone(), id);
        Ok(())
    }
}
