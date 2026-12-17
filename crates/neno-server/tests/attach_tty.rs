//! The debug attach command in a real terminal: raw mode, so every key
//! reaches the Session; the terminal's size, followed on SIGWINCH; and the
//! terminal restored on detach.

mod common;

use std::fs::File;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{Collected, DETACH_KEY, Sandbox, screen_of_size};
use rustix::fs::{Mode, OFlags};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, Winsize, tcgetattr, tcsetwinsize};

/// The attach command running on the slave side of a PTY this test drives
/// like a terminal emulator.
struct Terminal {
    master: File,
    slave: OwnedFd,
    output: Collected,
    attach: Child,
    stderr: Collected,
    cols: u16,
    rows: u16,
}

impl Terminal {
    fn attach(sandbox: &Sandbox, session: &str, cols: u16, rows: u16) -> Terminal {
        let master =
            openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let slave = rustix::fs::open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        set_size(&master, cols, rows);
        let master = File::from(master);
        let output = Collected::collect(master.try_clone().unwrap());
        let mut attach = sandbox
            .server()
            .args(["session", "attach", session])
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = Collected::collect(attach.stderr.take().unwrap());
        common::wait_for("the attach command to attach", || {
            stderr.text().contains("[attached").then_some(())
        });
        Terminal {
            master,
            slave,
            output,
            attach,
            stderr,
            cols,
            rows,
        }
    }

    fn type_bytes(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).unwrap();
    }

    /// Resizes the terminal and sends SIGWINCH, as a terminal emulator does.
    fn resize(&mut self, cols: u16, rows: u16) {
        set_size(&self.master, cols, rows);
        self.cols = cols;
        self.rows = rows;
        common::kill(self.attach.id(), "WINCH");
    }

    fn wait_for_line(&self, what: &str, matches: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + common::TIMEOUT;
        loop {
            let screen = screen_of_size(&self.output.bytes(), self.cols, self.rows);
            if let Some(line) = screen.lines().find(|line| matches(line)) {
                return line.to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; the screen:\n{screen}\nstderr: {}",
                self.stderr.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.attach.kill();
        let _ = self.attach.wait();
    }
}

fn set_size(fd: impl rustix::fd::AsFd, cols: u16, rows: u16) {
    tcsetwinsize(
        fd,
        Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
}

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
