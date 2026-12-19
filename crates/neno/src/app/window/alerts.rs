//! Alerts: a Tab's Session asking for the user's attention (the bell, a
//! notification sequence, a Recipe command that failed). Unless the user is
//! looking at that Tab (the active Tab of the focused window), the Tab gets
//! a marker until it is looked at, and the desktop shows a notification
//! (through the Core's [`Notifier`](super::super::notify::Notifier); a
//! newer one for the same Session replaces the last).

use neno_proto::Alert;

use super::super::notify::DesktopNotification;
use super::Window;

impl Window {
    /// Tab `id`'s Session raised `alerts`. Returns whether its marker
    /// appeared (the Tabs need showing again).
    pub(super) fn alerted(&mut self, id: u64, alerts: &[Alert]) -> bool {
        if self.focused && self.active == Some(id) {
            return false;
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return false;
        };
        let (host, shown) = (
            tab.connection().name().to_owned(),
            tab.connection().display_name(),
        );
        let summary = format!("{} on {shown}", tab.label());
        let key = format!("{host}/{}", tab.session_id().unwrap_or_default());
        for alert in alerts {
            self.core.notifier.notify(DesktopNotification {
                key: key.clone(),
                summary: summary.clone(),
                body: body(alert),
            });
        }
        let newly = !tab.alert;
        tab.alert = true;
        newly
    }

    /// The Tab the user is looking at loses its marker.
    pub(super) fn clear_seen_alert(&mut self) {
        if !self.focused {
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.alert = false;
        }
    }
}

/// A notification's text: what the program said, under its title.
fn body(alert: &Alert) -> String {
    if alert.bell.is_some() || alert.title.is_empty() {
        alert.body.clone()
    } else if alert.body.is_empty() {
        alert.title.clone()
    } else {
        format!("{}: {}", alert.title, alert.body)
    }
}
