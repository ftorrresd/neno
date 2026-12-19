//! A shell's output fed to a Session worker's terminal, the way the worker
//! feeds it: side effects on (the worker answers queries), presentation
//! facts applied, replies and clipboard writes taken after every read.
//!
//! A replica follows the worker like a Client's does: after a catch-up
//! snapshot it is fed every later event. Its digest must then match the
//! worker's, which is how a Client checks that it shows what the Session
//! does. (Except after a resize on the alternate screen, or a shrink of a
//! replica restored with one row of scrollback; see `Worker::resize`.)
//!
//! Input: `u8` columns, `u8` rows, then operations, each a byte whose value
//! modulo 8 is
//!
//! - 0 to 3: output: `u8` length, then that many bytes (one PTY read);
//! - 4: a resize: `u8` columns, `u8` rows;
//! - 5: a catch-up snapshot, restored into a new replica;
//! - 6: a plain-output catch-up, written into a new terminal;
//! - 7: new presentation facts: one `u8`.

use neno_vt::{Appearance, CellSize, DefaultColors, Rgb, Screen, Terminal, TerminalOptions};

use crate::input::Input;

/// The widest and tallest terminal the target makes. The worker allows up
/// to 4096; wider ones only make each input slower.
const MAX_COLS: u8 = 160;
const MAX_ROWS: u8 = 64;

struct Worker {
    terminal: Terminal,
    replica: Option<Terminal>,
    /// Whether the replica may still have the viewport pin its snapshot
    /// left on its screen: it was restored with one row of scrollback (with
    /// none, the screen's top row is the oldest) and no resize has parked
    /// the pin since.
    replica_pin_unparked: bool,
}

impl Worker {
    fn output(&mut self, data: &[u8]) {
        self.terminal.write(data);
        if let Some(replica) = &mut self.replica {
            replica.write(data);
        }
        self.pass_on_effects();
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        // libghostty-vt 1.1.0 resizes a restored alternate screen
        // differently from the original (neno-vt's ignored test
        // `a_restored_alternate_screen_resizes_like_the_original`): from
        // here on the replica can't be compared.
        if self.terminal.active_screen() == Screen::Alternate {
            self.replica = None;
        }
        // libghostty-vt 1.1.0 can't park the viewport pin of a terminal with
        // fewer than two rows of scrollback (neno-vt's ignored test
        // `a_restored_terminal_with_one_row_of_scrollback_trims_like_the_original`),
        // and a shrink of a restored one may keep a blank row the worker
        // trims: from here on the replica can't be compared.
        if let Some(replica) = &self.replica
            && self.replica_pin_unparked
        {
            if replica.scrollback_rows() >= 2 {
                self.replica_pin_unparked = false;
            } else if rows < replica.size().1 {
                self.replica = None;
            }
        }
        self.terminal.resize(cols, rows).expect("a resize");
        if let Some(replica) = &mut self.replica {
            replica.resize(cols, rows).expect("a resize");
        }
        self.pass_on_effects();
    }

    fn pass_on_effects(&mut self) {
        let _ = self.terminal.take_replies();
        let _ = self.terminal.take_clipboard_writes();
    }

    /// Checks that the replica shows what the worker does.
    fn check_replica(&self) {
        let Some(replica) = &self.replica else {
            return;
        };
        assert_eq!(
            replica.semantic_digest().expect("a replica's digest"),
            self.terminal
                .semantic_digest()
                .expect("the worker's digest"),
            "a replica that disagrees with the worker"
        );
    }
}

fn size(input: &mut Input<'_>) -> (u16, u16) {
    (
        u16::from(input.byte() % MAX_COLS) + 1,
        u16::from(input.byte() % MAX_ROWS) + 1,
    )
}

fn presentation(terminal: &mut Terminal, facts: u8) {
    let shade = |value: u8| Rgb {
        r: value,
        g: value,
        b: value,
    };
    let light = facts & 1 != 0;
    terminal
        .set_default_colors(&DefaultColors {
            foreground: shade(if light { 0x20 } else { 0xe0 }),
            background: shade(if light { 0xf0 } else { 0x10 }),
            cursor: (facts & 2 != 0).then(|| shade(facts)),
            palette: None,
        })
        .expect("default colours");
    terminal.set_appearance(Some(if light {
        Appearance::Light
    } else {
        Appearance::Dark
    }));
    terminal
        .set_cell_size(Some(CellSize {
            width: u32::from(facts >> 4) + 1,
            height: u32::from(facts >> 3) + 1,
        }))
        .expect("a cell size");
}

pub fn run(data: &[u8]) {
    let mut input = Input::new(data);
    let (cols, rows) = size(&mut input);
    let mut terminal = Terminal::new(cols, rows).expect("a terminal");
    terminal.set_side_effects(true).expect("side effects");
    presentation(&mut terminal, 0);
    let mut worker = Worker {
        terminal,
        replica: None,
        replica_pin_unparked: false,
    };
    while !input.is_empty() {
        match input.byte() % 8 {
            0..=3 => {
                let len = input.byte();
                worker.output(input.take(usize::from(len)));
            }
            4 => {
                let (cols, rows) = size(&mut input);
                worker.resize(cols, rows);
            }
            5 => {
                let snapshot = worker.terminal.snapshot().expect("a catch-up snapshot");
                worker.replica_pin_unparked = worker.terminal.scrollback_rows() == 1;
                worker.replica = Some(
                    Terminal::from_snapshot(&snapshot, &TerminalOptions::default())
                        .expect("a catch-up snapshot that doesn't restore"),
                );
                worker.check_replica();
            }
            6 => {
                let output = worker
                    .terminal
                    .plain_terminal_output()
                    .expect("a plain catch-up");
                let (cols, rows) = worker.terminal.size();
                let mut plain = Terminal::new(cols, rows).expect("a terminal");
                plain.write(&output);
            }
            _ => {
                presentation(&mut worker.terminal, input.byte());
                worker.terminal.report_color_change();
                worker.pass_on_effects();
            }
        }
    }
    worker.check_replica();
    let _ = worker.terminal.main_screen_output();
}

/// An input that writes each piece of `output` as one read.
fn reads(cols: u8, rows: u8, output: &[&[u8]]) -> Vec<u8> {
    let mut seed = vec![cols - 1, rows - 1];
    for piece in output {
        for part in piece.chunks(255) {
            seed.push(0);
            seed.push(part.len() as u8);
            seed.extend_from_slice(part);
        }
    }
    seed
}

/// Queries the worker answers, and other sequences shells and full-screen
/// programs write.
const PROGRAMS: [&[u8]; 6] = [
    b"\x1b[c\x1b[>c\x1b[6n\x1b[?996n\x1b]10;?\x1b\\\x1b]11;?\x07\x1b]4;1;?\x07\x1b[18t\x1b[14t\x1b[>q\x1b[?u",
    b"\x1b[?2004h\x1b[?2031h\x1b[?2048h\x1b[?1000;1006h\x1b[>1u\x1b[?25l\x1b[3 q",
    b"\x1b[1;24r\x1b[24;1H\n\n\x1bM\x1b[2;3H\x1b[4h\xe2\x94\x8c\xe2\x94\x80\x1b[4l\x1b[10@\x1b[3P\x1b[2L\x1b[1M\x1b[r",
    b"\x1bP$q\"p\x1b\\\x1bP+q544e\x1b\\\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\\x1b#8",
    b"\x1b]52;c;\x1b\\\x1b]1337;Copy=;aGk=\x07\x1b]22;text\x07\x1b[?1049h\x1b[?1049h\x1b[?47l\x1b[?1047h",
    b"\x1b(0lqk\x1b(B\x1b[1;2;3;4;5;7;9;21;53m\x1b[58:2::1:2:3m\x1b[4:3mcurly\x1b[0m\t\x1b[3g\x1bH\x1b[?3h\x1b[?3l",
];

pub fn seeds() -> Vec<Vec<u8>> {
    let shell = crate::journal::SHELL_OUTPUT;
    let mut seeds = vec![
        reads(80, 24, &shell),
        reads(20, 5, &shell),
        reads(80, 24, &PROGRAMS),
    ];
    // A catch-up in the middle, after half an escape sequence, then a
    // resize and more output.
    let mut caught_up = reads(80, 24, &shell[..6]);
    caught_up.extend([5, 0, 2]);
    caught_up.extend_from_slice(b"\x1b[");
    caught_up.push(5);
    caught_up.extend(reads(80, 24, &PROGRAMS[..3])[2..].iter().copied());
    caught_up.extend([4, 99, 9, 6, 7, 0x51, 5]);
    caught_up.extend(reads(80, 24, &shell[6..])[2..].iter().copied());
    seeds.push(caught_up);
    seeds
}
