//! Alerts: the Session asking for the user's attention. Every attached
//! connection gets one as an event, outside the screen's event order. One
//! raised while nothing is attached is remembered, shown in listings, and
//! sent to the next connection that attaches, after its catch-up.
//!
//! Only the command runner raises them so far (a command that failed); the
//! bell and desktop-notification sequences are to come.

use neno_proto::{Alert, Body, Envelope};

use super::clients::ClientId;
use super::{SessionState, log};

/// The most Alerts remembered while nothing is attached; older ones are
/// forgotten first.
const MAX_REMEMBERED: usize = 16;

impl SessionState {
    /// Tells every attached connection, or remembers the Alert while
    /// nothing is attached.
    pub(super) fn raise_alert(&mut self, alert: Alert) {
        if self.clients.attached() > 0 {
            self.clients
                .broadcast_except(Envelope::event(Body::Alert(alert)), &[]);
            return;
        }
        log(format_args!("remembered an Alert until something attaches"));
        if self.alerts.len() == MAX_REMEMBERED {
            self.alerts.remove(0);
        }
        self.alerts.push(alert);
    }

    /// Sends the remembered Alerts to a connection that just attached, and
    /// forgets them.
    pub(super) fn deliver_alerts(&mut self, id: ClientId) {
        for alert in std::mem::take(&mut self.alerts) {
            self.clients.send(id, Envelope::event(Body::Alert(alert)));
        }
    }
}
