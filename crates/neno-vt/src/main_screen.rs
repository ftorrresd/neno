//! Putting a terminal back the way its shell left it, once the program that
//! was running in it is gone: what a saved screen is exported as, and what
//! Recovery starts from.

use crate::{Error, Terminal, ffi};

/// One of a terminal's two screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// The main screen, with the scrollback: where a shell prints.
    Primary,
    /// The alternate screen that full-screen programs (editors, pagers)
    /// draw on. It has no scrollback.
    Alternate,
}

/// Cancels whatever escape sequence the parser is in (CAN).
const CANCEL: &[u8] = b"\x18";

/// Leaves the alternate screen, entered with any of modes 1049, 1047 and 47,
/// restoring the cursor that 1049 saved.
const LEAVE_ALTERNATE_SCREEN: [&[u8]; 3] = [b"\x1b[?1049l", b"\x1b[?1047l", b"\x1b[?47l"];

impl Terminal {
    /// Which screen is showing.
    pub fn active_screen(&self) -> Screen {
        match self.get_int(ffi::GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN) {
            Some(ffi::GHOSTTY_TERMINAL_SCREEN_ALTERNATE) => Screen::Alternate,
            _ => Screen::Primary,
        }
    }

    /// Switches back to the main screen if a full-screen program left the
    /// alternate one showing, cancelling any sequence it was half-way
    /// through. Changes nothing while the main screen shows.
    pub fn leave_alternate_screen(&mut self) {
        if self.active_screen() == Screen::Primary {
            return;
        }
        // A cancelled UTF-8 character leaves a replacement character, on
        // the screen being left.
        self.write(CANCEL);
        for leave in LEAVE_ALTERNATE_SCREEN {
            if self.active_screen() == Screen::Primary {
                return;
            }
            self.write(leave);
        }
    }

    /// Bytes that recreate the main screen and its scrollback, as the shell
    /// left them, when written to an empty terminal of the same size: the
    /// alternate screen is left first (see
    /// [`Terminal::leave_alternate_screen`]), then the result is
    /// [`Terminal::plain_terminal_output`] without the half-received escape
    /// sequence, which nothing will ever finish.
    ///
    /// This is how a saved screen is exported for a Session whose programs
    /// are gone.
    pub fn main_screen_output(&mut self) -> Result<Vec<u8>, Error> {
        self.leave_alternate_screen();
        self.screen_output()
    }
}
