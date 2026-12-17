//! A journal file (`neno_server::saved::journal`): cut short, damaged, or
//! written by a worker with a bug.
//!
//! Input: a flags byte, then the file. Flag bit 0 fixes up the checksums
//! before reading ([`crate::repair::journal`]).
//!
//! Checks that the records read are exactly the bytes they came from, that
//! the journal ends where its reader says, and replays a journal that starts
//! a Session (`journal.<G>.0`) through `saved::load`, as Recovery and
//! `session export` do.

use neno_server::saved::journal::{
    JOURNAL_FORMAT, JOURNAL_MAGIC, JournalEnd, JournalEvent, JournalHeader, encode_record,
    parse_journal,
};
use neno_server::saved::{self, FileHeader, journal_name};
use neno_vt::TerminalOptions;

use crate::input::Input;
use crate::repair;
use crate::scratch::Scratch;

pub fn run(data: &[u8]) {
    let mut input = Input::new(data);
    let flags = input.byte();
    let mut file = input.rest().to_vec();
    if flags & 1 != 0 {
        repair::journal(&mut file);
    }
    let Ok(journal) = parse_journal(&file) else {
        return;
    };
    let (_, after_header) = FileHeader::decode(JOURNAL_MAGIC, &file).expect("a header it read");
    let start = file.len() - after_header.len();
    let mut records = Vec::new();
    let mut sequence = journal.header.sequence;
    for record in &journal.records {
        sequence = sequence.checked_add(1).expect("a sequence after u64::MAX");
        assert_eq!(record.sequence, sequence, "records out of order");
        records.extend(encode_record(
            journal.header.generation,
            record.sequence,
            record.event,
        ));
    }
    let end = start + records.len();
    assert_eq!(
        file.get(start..end),
        Some(&records[..]),
        "records that don't re-encode to their bytes"
    );
    match journal.end {
        JournalEnd::Complete => assert_eq!(end, file.len(), "a complete journal with bytes left"),
        JournalEnd::Incomplete | JournalEnd::Damaged(_) => {
            assert!(end < file.len(), "a journal cut short with nothing left")
        }
    }

    if journal.header.sequence == 0 {
        let dir = Scratch::new();
        dir.write(&journal_name(journal.header.generation, 0), &file);
        if let Ok(mut screen) = saved::load(dir.path(), &TerminalOptions::default()) {
            assert_eq!(screen.generation, journal.header.generation);
            let _ = screen.terminal.main_screen_output();
        }
    }
}

/// A journal's header.
pub fn header(generation: u64, sequence: u64, cols: u16, rows: u16) -> JournalHeader {
    JournalHeader {
        format: JOURNAL_FORMAT,
        session_id: "0123456789abcdef0123456789abcdef".to_owned(),
        release_id: "0.1.0-fuzz".to_owned(),
        generation,
        sequence,
        cols,
        rows,
        created_at: 1_765_000_000,
    }
}

/// A journal file with `events` after `header`'s point.
pub fn file(header: &JournalHeader, events: &[JournalEvent<'_>]) -> Vec<u8> {
    let json = serde_json::to_vec(header).expect("JSON");
    let mut bytes = FileHeader::encode(JOURNAL_MAGIC, &json);
    for (n, event) in events.iter().enumerate() {
        bytes.extend(encode_record(
            header.generation,
            header.sequence + 1 + n as u64,
            *event,
        ));
    }
    bytes
}

/// What a shell might write, in the pieces a worker reads it in.
pub const SHELL_OUTPUT: [&[u8]; 8] = [
    b"\x1b]7;file://host/home/neno-test\x1b\\\x1b]133;A\x1b\\$ ",
    b"ls --color\r\n",
    b"\x1b[0m\x1b[01;34mbin\x1b[0m  notes.txt  \x1b[01;32mrun.sh\x1b[0m\r\n",
    b"\x1b]133;D;0\x1b\\$ vim notes.txt\r\n\x1b[?1049h\x1b[22;0;0t\x1b[?1h\x1b=\x1b[H\x1b[2J",
    b"\x1b[38;2;200;100;50mhello\x1b[m \xe4\xbd\xa0\xe5\xa5\xbd \xf0\x9f\x98\x80\x1b[2;1H~\r\n~",
    b"\x1b[?1049l\x1b[23;0;0t\r\x1b[K$ printf '\\e[1;31mred\\e[0m wrapped line that is longer than the terminal is wide, so it wraps'\r\n",
    b"\x1b[1;31mred\x1b[0m wrapped line that is longer than the terminal is wide, so it wraps\r\n$ \x1b[",
    b"5n\x1b]52;c;aGVsbG8=\x07\x1b]0;title\x07",
];

/// Events of a short session: output, a resize, more output.
pub fn events() -> Vec<JournalEvent<'static>> {
    let mut events: Vec<_> = SHELL_OUTPUT
        .iter()
        .map(|&o| JournalEvent::Output(o))
        .collect();
    events.insert(
        3,
        JournalEvent::Resize {
            cols: 100,
            rows: 30,
        },
    );
    events.push(JournalEvent::Resize { cols: 40, rows: 10 });
    events.push(JournalEvent::Output(b""));
    events
}

pub fn seeds() -> Vec<Vec<u8>> {
    let events = events();
    let mut seeds = Vec::new();
    for flags in [0u8, 1] {
        for file in [
            file(&header(1, 0, 80, 24), &events),
            file(&header(3, 0, 1, 1), &events[..4]),
            file(&header(2, 41, 132, 43), &events),
            file(&header(1, 0, 80, 24), &[]),
        ] {
            seeds.push([&[flags][..], &file].concat());
        }
    }
    // Cut short inside a record, and with a damaged record.
    let whole = file(&header(1, 0, 80, 24), &events);
    seeds.push([&[0][..], &whole[..whole.len() - 5]].concat());
    let mut damaged = whole.clone();
    let last = damaged.len() - 3;
    damaged[last] ^= 0x40;
    seeds.push([&[0][..], &damaged].concat());
    seeds
}
