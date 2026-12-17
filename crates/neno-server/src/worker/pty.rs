//! The Session's pseudo-terminal.

use std::io;
use std::os::fd::OwnedFd;

use rustix::fs::{Mode, OFlags};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{InputModes, OptionalActions, Winsize, tcgetattr, tcsetattr, tcsetwinsize};

/// Both ends of a new PTY.
pub struct Pty {
    /// The worker's end, non-blocking.
    pub master: OwnedFd,
    /// The shell's end: its standard streams and controlling terminal.
    pub slave: OwnedFd,
}

/// Opens a PTY of `cols` × `rows` cells, set up the way sshd and terminal
/// emulators set theirs up.
pub fn open(cols: u16, rows: u16) -> io::Result<Pty> {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
    grantpt(&master)?;
    unlockpt(&master)?;
    let name = ptsname(&master, Vec::new())?;
    // TIOCGPTPEER would avoid the path, but needs Linux 4.13.
    let slave = rustix::fs::open(
        name.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    // A new PTY lacks IUTF8, which cooked mode needs to erase a multibyte
    // character with one backspace.
    let mut termios = tcgetattr(&slave)?;
    termios.input_modes |= InputModes::IUTF8;
    tcsetattr(&slave, OptionalActions::Now, &termios)?;
    resize(&master, cols, rows)?;
    rustix::io::ioctl_fionbio(&master, true)?;
    Ok(Pty { master, slave })
}

/// Sets the PTY's size. The kernel signals the foreground programs with
/// SIGWINCH if it changed.
pub fn resize(master: &OwnedFd, cols: u16, rows: u16) -> io::Result<()> {
    tcsetwinsize(
        master,
        Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )?;
    Ok(())
}
