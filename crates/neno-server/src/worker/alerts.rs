//! Alerts: the Session asking for the user's attention. Every attached
//! connection gets one as an event, outside the screen's event order. One
//! raised while nothing is attached is remembered, shown in listings, and
//! sent to the next connection that attaches, after its catch-up.
//!
//! What raises one: a command the runner typed that failed
//! (`runner.rs`), the bell, and the desktop-notification sequences OSC 9
//! and OSC 777 `notify` ([`SessionState::attention`], from the worker's
//! terminal). A program may ring the bell in a loop: a bell within
//! [`BELL_INTERVAL`] of the last one that raised an Alert raises none. A
//! notification's text comes from the program, so it is cut to
//! [`MAX_ALERT_TITLE_LEN`] and [`MAX_ALERT_BODY_LEN`] bytes and its control
//! characters become spaces before it goes anywhere.

use std::time::Duration;

use tokio::time::Instant;

use neno_proto::{
    Alert, AlertBell, AlertNotification, Body, Envelope, MAX_ALERT_BODY_LEN, MAX_ALERT_TITLE_LEN,
};
use neno_vt::Attention;

use super::clients::ClientId;
use super::{SessionState, log};

/// The most Alerts remembered while nothing is attached; older ones are
/// forgotten first.
const MAX_REMEMBERED: usize = 16;

/// Bells closer together than this raise one Alert.
const BELL_INTERVAL: Duration = Duration::from_secs(1);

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

    /// A program asked for the user's attention, at `now`.
    pub(super) fn attention(&mut self, attention: Attention, now: Instant) {
        let alert = match attention {
            Attention::Bell => {
                if self
                    .last_bell
                    .is_some_and(|last| now.duration_since(last) < BELL_INTERVAL)
                {
                    return;
                }
                self.last_bell = Some(now);
                bell_alert()
            }
            Attention::Notification { title, body } => notification_alert(&title, &body),
        };
        self.raise_alert(alert);
    }
}

fn bell_alert() -> Alert {
    Alert {
        title: "Bell".to_owned(),
        body: "A program rang the bell.".to_owned(),
        bell: Some(AlertBell {}),
        ..Alert::default()
    }
}

/// The Alert for a desktop-notification sequence: its title (or
/// "Notification" without one) and body, made safe to show.
fn notification_alert(title: &str, body: &str) -> Alert {
    let title = clean(title, MAX_ALERT_TITLE_LEN);
    let body = clean(body, MAX_ALERT_BODY_LEN);
    Alert {
        title: if title.is_empty() {
            "Notification".to_owned()
        } else {
            title.clone()
        },
        body: body.clone(),
        notification: Some(AlertNotification { title, body }),
        ..Alert::default()
    }
}

/// `text` with control characters as spaces, cut to at most `max` bytes at
/// a character boundary.
fn clean(text: &str, max: usize) -> String {
    let mut cleaned = String::with_capacity(text.len().min(max));
    for c in text.chars().map(|c| if c.is_control() { ' ' } else { c }) {
        if cleaned.len() + c.len_utf8() > max {
            break;
        }
        cleaned.push(c);
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_cuts_at_a_character_boundary() {
        assert_eq!(clean("aé", 2), "a");
        assert_eq!(clean("a\u{7}b\nc", 10), "a b c");
    }
}
