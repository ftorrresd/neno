//! The debug attach command in a real terminal: raw mode, so every key
//! reaches the Session; the terminal's size, followed on SIGWINCH; and the
//! terminal restored on detach.

mod common;

use std::time::{Duration, Instant};

use common::tty::Terminal;
use common::{DETACH_KEY, Sandbox, screen_of_size};
use rustix::termios::{LocalModes, tcgetattr};

#[test]
fn the_session_takes_the_size_of_the_attaching_terminal_and_follows_it() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut terminal = Terminal::attach(&sandbox, &session, 100, 30);

    terminal.type_bytes(b"stty size\r");
    terminal.wait_for_line("the first size", |line| line == "30 100");

    terminal.resize(120, 40);

    // SIGWINCH and the typed command race inside the attach command, so
    // ask until the answer changes.
    let deadline = Instant::now() + common::TIMEOUT;
    loop {
        terminal.type_bytes(b"stty size\r");
        std::thread::sleep(Duration::from_millis(100));
        let screen = screen_of_size(&terminal.output.bytes(), 120, 40);
        if screen.lines().any(|line| line == "40 120") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the size never changed:\n{screen}"
        );
    }
}

#[test]
fn every_key_reaches_the_session_including_ctrl_c() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut terminal = Terminal::attach(&sandbox, &session, 80, 24);

    terminal.type_bytes(b"sleep 30; echo slept\r");
    std::thread::sleep(Duration::from_millis(300));
    terminal.type_bytes(&[0x03]);
    terminal.type_bytes(b"echo interrupted\r");

    terminal.wait_for_line("the shell after Ctrl+C", |line| line == "interrupted");
    assert!(!terminal.output.text().contains("\nslept"));
}

#[test]
fn detaching_gives_the_terminal_back_as_it_was() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut terminal = Terminal::attach(&sandbox, &session, 80, 24);
    let raw = tcgetattr(&terminal.slave).unwrap();
    assert!(
        !raw.local_modes.contains(LocalModes::ICANON),
        "raw while attached"
    );

    terminal.type_bytes(&[DETACH_KEY]);

    let status = common::wait_for("the attach command to exit", || {
        terminal.attach.try_wait().unwrap()
    });
    assert!(status.success());
    let restored = tcgetattr(&terminal.slave).unwrap();
    assert!(
        restored
            .local_modes
            .contains(LocalModes::ICANON | LocalModes::ECHO)
    );
    assert!(terminal.stderr.text().contains("[detached"));
}
