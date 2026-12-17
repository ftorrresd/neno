//! What a worker started with `--recover` brings back of an Interrupted
//! Session (see [`crate::recover`] for when that happens).
//!
//! In order, before the new shell starts:
//!
//! 1. Read the Session's record: its name, creation time, last working
//!    directory and presentation facts come from there.
//! 2. Pick the new generation: one more than any the record or a saved
//!    file names, and record it at once, so a Recovery that fails half-way
//!    never lets a later one start the same generation again.
//! 3. Load the saved screen ([`crate::saved::load`]): the last snapshot that
//!    reads and the valid part of the journals after it, replayed with side
//!    effects off. If nothing reads, the screen starts empty and the banner
//!    says so; the record and the Session's history still come back.
//! 4. Reset what the programs that are gone left switched on
//!    ([`RESET`]): the alternate screen, keyboard and mouse modes, colours
//!    they set, their title.
//! 5. Print the banner: why the programs stopped, where the new shell
//!    starts, and any warning (a working directory that is gone, a saved
//!    screen that is damaged).
//!
//! The result is the new generation's first snapshot (see
//! `Saving::start_recovered`). The shell starts in the last working
//! directory, or the home directory if that is gone. Its integration reads
//! the Session's own history back at its first prompt. Nothing else is
//! restored: no environment variable (ADR 0011), no program, no command.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use neno_vt::{Terminal, TerminalOptions};

use super::presentation::Presentation;
use super::{Size, log, sync};
use crate::identity;
use crate::record::SessionRecord;
use crate::saved::journal::JournalEnd;
use crate::saved::{self, SavedFiles};

/// Turns off what programs that are gone may have left on, written to the
/// restored terminal after it left the alternate screen. A new shell finds
/// the terminal as a fresh one would be, except for its contents, and the
/// Client encodes keys, mouse and paste the plain way again.
const RESET: &[u8] = concat!(
    // A soft reset (DECSTR): attributes, cursor visible, insert, origin
    // and wrap modes, cursor and keypad keys, scroll region, character
    // sets, saved cursor.
    "\x1b[!p",
    // Cursor keys and keypad, in case DECSTR left them.
    "\x1b[?1l\x1b>",
    // Mouse reporting and its formats.
    "\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l",
    "\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l",
    // Focus events, bracketed paste, synchronized output.
    "\x1b[?1004l\x1b[?2004l\x1b[?2026l",
    // Colour-scheme and size reports, Kitty paste events, win32 input.
    "\x1b[?2031l\x1b[?2048l\x1b[?5522l\x1b[?9001l",
    // Every Kitty keyboard flag set (popping more than the stack holds
    // empties it), and modifyOtherKeys back to its default.
    "\x1b[<99u\x1b[>4m",
    // The cursor shape, an open hyperlink, the colours programs set
    // (the Theme's show again) and the title.
    "\x1b[0 q",
    "\x1b]8;;\x1b\\",
    "\x1b]104\x1b\\\x1b]110\x1b\\\x1b]111\x1b\\\x1b]112\x1b\\",
    "\x1b]2;\x1b\\",
    "\x1b[0m",
)
.as_bytes();

/// Cancels whatever escape sequence the parser is half-way through.
const CANCEL: &[u8] = b"\x18";

/// What the worker knows of the Session it Recovers.
pub(super) struct Recovery {
    /// What the Session's last worker recorded.
    pub previous: SessionRecord,
    /// The generation the new worker starts.
    pub generation: u64,
    /// The machine restarted since the last worker started (rather than
    /// the worker being killed).
    pub rebooted: bool,
    /// The terminal as saved, if anything saved could be read.
    screen: Option<saved::SavedScreen>,
    /// Why the saved screen is missing or partly damaged, for the banner.
    damage: Option<Damage>,
}

/// What went wrong with the saved screen.
enum Damage {
    /// Nothing could be read.
    Unreadable,
    /// It is shown up to a damaged record.
    Partly,
}

impl Recovery {
    /// Reads what the Session's directory holds, and records the new
    /// generation in it.
    pub fn read(dir: &Path) -> io::Result<Recovery> {
        let previous = SessionRecord::read(dir)?;
        let saved = SavedFiles::list(dir)?;
        let newest_saved = saved
            .snapshots
            .iter()
            .chain(&saved.journals)
            .map(|position| position.generation)
            .max();
        let generation = previous
            .generation
            .unwrap_or(sync::FIRST_GENERATION)
            .max(newest_saved.unwrap_or(sync::FIRST_GENERATION))
            + 1;
        SessionRecord {
            generation: Some(generation),
            ..previous.clone()
        }
        .write(dir)?;
        let rebooted = identity::boot_id().is_ok_and(|boot| boot != previous.worker.boot_id);
        let (screen, damage) = match saved::load(dir, &TerminalOptions::default()) {
            Ok(screen) => {
                let damage = match &screen.journal_end {
                    JournalEnd::Damaged(reason) => {
                        log(format_args!(
                            "part of the saved screen is damaged: {reason}"
                        ));
                        Some(Damage::Partly)
                    }
                    _ => None,
                };
                log(format_args!(
                    "Recovering the saved screen up to event {} of generation {}",
                    screen.sequence, screen.generation
                ));
                (Some(screen), damage)
            }
            Err(error) => {
                log(format_args!("the saved screen can't be read: {error}"));
                (None, Some(Damage::Unreadable))
            }
        };
        Ok(Recovery {
            previous,
            generation,
            rebooted,
            screen,
            damage,
        })
    }

    /// The size the saved screen had, if one was read.
    pub fn saved_size(&self) -> Option<Size> {
        self.screen.as_ref().map(|screen| {
            let (cols, rows) = screen.terminal.size();
            Size { cols, rows }
        })
    }

    /// The presentation facts the last attacher in Control sent, if they
    /// were recorded.
    pub fn presentation(&self) -> Option<Presentation> {
        Presentation::from_record(self.previous.presentation.as_ref()?)
    }

    /// Where the new shell starts: the last working directory, if it is
    /// still there; otherwise `home`, with a warning for the banner.
    pub fn working_directory(&self, home: &Path) -> (PathBuf, Option<String>) {
        match &self.previous.cwd {
            Some(cwd) if usable_directory(cwd) => (cwd.clone(), None),
            Some(cwd) => {
                log(format_args!(
                    "the Session's working directory {} is gone; its shell starts in {}",
                    cwd.display(),
                    home.display()
                ));
                (
                    home.to_owned(),
                    Some(format!(
                        "{} is gone, so the shell started in your home directory.",
                        cwd.display()
                    )),
                )
            }
            None => (home.to_owned(), None),
        }
    }

    /// The terminal the new generation starts with, at `size`: the saved
    /// screen (or an empty one), the programs' modes reset, and the banner.
    /// Side effects are off.
    pub fn terminal(&mut self, size: Size, banner: &Banner) -> Result<Terminal, neno_vt::Error> {
        let mut terminal = match self.screen.take() {
            Some(screen) => {
                let mut terminal = screen.terminal;
                // A half-received sequence would swallow the reset.
                terminal.write(CANCEL);
                terminal.leave_alternate_screen();
                terminal.write(RESET);
                if terminal.size() != (size.cols, size.rows) {
                    terminal.resize(size.cols, size.rows)?;
                }
                terminal
            }
            None => Terminal::new(size.cols, size.rows)?,
        };
        terminal.write(&banner.render(self));
        Ok(terminal)
    }
}

/// What the banner says besides why the Session was Recovered.
pub(super) struct Banner {
    /// Where the new shell started.
    pub cwd: PathBuf,
    /// Whether the shell's integration brings its history back.
    pub history: bool,
    /// A working directory that is gone.
    pub cwd_warning: Option<String>,
}

impl Banner {
    /// The banner's bytes, starting on a line of its own.
    fn render(&self, recovery: &Recovery) -> Vec<u8> {
        let mut lines = vec![
            if recovery.rebooted {
                "This machine restarted, so the programs running in this Session stopped."
            } else {
                "neno-server stopped, so the programs running in this Session stopped."
            }
            .to_owned(),
            format!("Recovered with a new shell in {}.", self.cwd.display()),
            if self.history {
                "Its command history is back. Nothing was run again."
            } else {
                "Nothing was run again."
            }
            .to_owned(),
        ];
        if let Some(warning) = &self.cwd_warning {
            lines.push(format!("Warning: {warning}"));
        }
        match recovery.damage {
            Some(Damage::Unreadable) => lines.push(
                "Warning: the saved screen could not be read, so the old screen and \
                 scrollback are not shown."
                    .to_owned(),
            ),
            Some(Damage::Partly) => lines.push(
                "Warning: part of the saved screen was damaged; it is shown up to there."
                    .to_owned(),
            ),
            None => {}
        }
        let mut bytes = b"\r\n".to_vec();
        for line in lines {
            bytes.extend_from_slice(b"\x1b[1mneno:\x1b[22m ");
            bytes.extend(line.replace(['\r', '\n'], " ").into_bytes());
            bytes.extend_from_slice(b"\r\n");
        }
        bytes
    }
}

/// Whether a shell can start in `dir`: an absolute path to a directory this
/// user may enter.
pub(super) fn usable_directory(dir: &Path) -> bool {
    dir.is_absolute()
        && fs::metadata(dir).is_ok_and(|meta| meta.is_dir())
        && rustix::fs::access(dir, rustix::fs::Access::EXEC_OK).is_ok()
}
