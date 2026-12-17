//! The debug attach command on the slave side of a PTY, driven like a
//! terminal emulator drives it.

use std::fs::File;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};

use super::{Collected, Sandbox, screen_of_size};

/// The attach command running on the slave side of a PTY this test drives
/// like a terminal emulator.
pub struct Terminal {
    master: File,
    pub slave: OwnedFd,
    pub output: Collected,
    pub attach: Child,
    pub stderr: Collected,
    pub cols: u16,
    pub rows: u16,
}

impl Terminal {
    pub fn attach(sandbox: &Sandbox, session: &str, cols: u16, rows: u16) -> Terminal {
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
        super::wait_for("the attach command to attach", || {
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

    pub fn type_bytes(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).unwrap();
    }

    /// Resizes the terminal and sends SIGWINCH, as a terminal emulator does.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        set_size(&self.master, cols, rows);
        self.cols = cols;
        self.rows = rows;
        super::kill(self.attach.id(), "WINCH");
    }

    pub fn wait_for_line(&self, what: &str, matches: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + super::TIMEOUT;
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

impl Terminal {
    /// Waits until the attach command's own messages (on stderr) include
    /// `needle` `count` times.
    pub fn wait_for_notice(&self, what: &str, needle: &str, count: usize) {
        let deadline = Instant::now() + super::TIMEOUT;
        while self.stderr.text().matches(needle).count() < count {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; stderr: {}",
                self.stderr.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Presses a key that the attach command acts on itself.
    pub fn press(&mut self, key: u8) {
        self.type_bytes(&[key]);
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
