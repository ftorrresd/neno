//! A terminal with side effects on records programs asking for the user's
//! attention: the bell (BEL) and desktop-notification sequences (OSC 9,
//! OSC 777). A Session's worker turns them into Alerts. A replica, with
//! side effects off, records nothing.

use neno_vt::{Attention, Terminal};

fn worker_terminal() -> Terminal {
    let mut terminal = Terminal::new(80, 24).unwrap();
    terminal.set_side_effects(true).unwrap();
    terminal
}

#[test]
fn the_bell_asks_for_attention() {
    let mut terminal = worker_terminal();
    terminal.write(b"done\x07");

    assert_eq!(terminal.take_attention(), [Attention::Bell]);
    assert!(terminal.take_attention().is_empty());
}

#[test]
fn osc_9_is_a_notification_with_a_body() {
    let mut terminal = worker_terminal();
    terminal.write(b"\x1b]9;Build finished\x1b\\");

    assert_eq!(
        terminal.take_attention(),
        [Attention::Notification {
            title: String::new(),
            body: "Build finished".to_owned(),
        }]
    );
}

#[test]
fn osc_777_notify_has_a_title_and_a_body() {
    let mut terminal = worker_terminal();
    terminal.write(b"\x1b]777;notify;Claude Code;Needs your input\x07");

    assert_eq!(
        terminal.take_attention(),
        [Attention::Notification {
            title: "Claude Code".to_owned(),
            body: "Needs your input".to_owned(),
        }]
    );
}

#[test]
fn a_bell_that_ends_an_osc_is_not_a_bell() {
    let mut terminal = worker_terminal();
    terminal.write(b"\x1b]0;a title\x07\x1b]9;4;1;50\x07");

    assert!(terminal.take_attention().is_empty());
}

#[test]
fn a_replica_records_no_attention() {
    let mut terminal = Terminal::new(80, 24).unwrap();
    terminal.write(b"\x07\x1b]9;hi\x07");

    assert!(terminal.take_attention().is_empty());
}
