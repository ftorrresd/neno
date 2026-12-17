//! A Session directory's saved screen, read with `saved::load` like
//! Recovery and `session export` read it: the newest snapshot that reads,
//! then the chain of journals after it, falling back to older starts.
//!
//! Input: up to [`MAX_FILES`] files, each
//!
//! ```text
//! u8   kind        0 journal.<G>.<S>, 1 snapshot.<G>.<S>,
//!                  2 .snapshot.<G>.<S>.tmp-1 (a leftover), 3 another name
//! u8   G
//! u16  S
//! u8   flags       bit 0: fix up its checksums (crate::repair)
//! u16  len, then len bytes of contents
//! ```

use neno_server::saved::journal::JournalEvent;
use neno_server::saved::snapshot::encode_snapshot_file;
use neno_server::saved::{self, SavedFiles, journal_name, snapshot_name};
use neno_vt::{Terminal, TerminalOptions};

use crate::input::{self, Input};
use crate::scratch::Scratch;
use crate::{journal, repair, snapshot_file};

/// The most files one input writes.
const MAX_FILES: usize = 16;

pub fn run(data: &[u8]) {
    let mut input = Input::new(data);
    let dir = Scratch::new();
    for _ in 0..MAX_FILES {
        if input.is_empty() {
            break;
        }
        let kind = input.byte() % 4;
        let generation = u64::from(input.byte());
        let sequence = u64::from(input.u16());
        let repair = input.byte() & 1 != 0;
        let contents = input.chunk();
        let (name, contents) = match kind {
            0 => {
                let mut contents = contents.to_vec();
                if repair {
                    repair::journal(&mut contents);
                }
                (journal_name(generation, sequence), contents)
            }
            1 if repair => (
                snapshot_name(generation, sequence),
                repair::snapshot(contents),
            ),
            1 => (snapshot_name(generation, sequence), contents.to_vec()),
            2 => (
                format!(".snapshot.{generation}.{sequence}.tmp-1"),
                contents.to_vec(),
            ),
            _ => (
                format!("journal.{generation}.{sequence}.old"),
                contents.to_vec(),
            ),
        };
        dir.write(&name, &contents);
    }

    let Ok(mut screen) = saved::load(dir.path(), &TerminalOptions::default()) else {
        return;
    };
    let files = SavedFiles::list(dir.path()).expect("listing the scratch folder");
    assert!(
        files
            .snapshots
            .iter()
            .chain(&files.journals)
            .any(|file| file.generation == screen.generation),
        "a saved screen of a generation no file has"
    );
    let _ = screen.terminal.main_screen_output();
}

/// One file of an input.
fn entry(out: &mut Vec<u8>, kind: u8, generation: u8, sequence: u16, contents: &[u8]) {
    out.push(kind);
    out.push(generation);
    out.extend_from_slice(&sequence.to_be_bytes());
    out.push(0);
    input::chunk(out, contents);
}

/// A snapshot file of the terminal after the first `count` of `events`.
fn snapshot_after(events: &[JournalEvent<'_>], count: usize) -> Vec<u8> {
    let mut terminal = Terminal::new(80, 24).expect("a terminal");
    for event in &events[..count] {
        match *event {
            JournalEvent::Output(data) => terminal.write(data),
            JournalEvent::Resize { cols, rows } => terminal.resize(cols, rows).expect("a resize"),
        }
    }
    let (cols, rows) = terminal.size();
    let mut header = snapshot_file::header(cols, rows);
    header.sequence = count as u64;
    encode_snapshot_file(header, &terminal.snapshot().expect("a snapshot"))
}

/// Directories a worker leaves: a fresh Session, one with a snapshot, one
/// in the middle of committing a snapshot, a chain of journals, and a
/// Session recovered into a new generation.
pub fn seeds() -> Vec<Vec<u8>> {
    let events = journal::events();
    let header = journal::header;
    let mut seeds = Vec::new();

    let mut fresh = Vec::new();
    entry(
        &mut fresh,
        0,
        1,
        0,
        &journal::file(&header(1, 0, 80, 24), &events),
    );
    seeds.push(fresh);

    let mut snapshotted = Vec::new();
    entry(&mut snapshotted, 1, 1, 5, &snapshot_after(&events, 5));
    entry(
        &mut snapshotted,
        0,
        1,
        5,
        &journal::file(&header(1, 5, 80, 24), &events[5..]),
    );
    seeds.push(snapshotted.clone());

    let mut committing = snapshotted.clone();
    entry(
        &mut committing,
        0,
        1,
        0,
        &journal::file(&header(1, 0, 80, 24), &events[..5]),
    );
    entry(&mut committing, 2, 1, 9, &snapshot_after(&events, 9)[..100]);
    seeds.push(committing);

    let mut chain = Vec::new();
    entry(
        &mut chain,
        0,
        1,
        0,
        &journal::file(&header(1, 0, 80, 24), &events[..3]),
    );
    entry(
        &mut chain,
        0,
        1,
        3,
        &journal::file(&header(1, 3, 80, 24), &events[3..7]),
    );
    entry(
        &mut chain,
        0,
        1,
        7,
        &journal::file(&header(1, 7, 80, 24), &events[7..]),
    );
    seeds.push(chain);

    let mut recovered = snapshotted;
    entry(
        &mut recovered,
        0,
        2,
        0,
        &journal::file(&header(2, 0, 100, 30), &events[..4]),
    );
    seeds.push(recovered);

    let mut unreadable_snapshot = Vec::new();
    let mut header_of_other_release = snapshot_file::header(80, 24);
    header_of_other_release.snapshot_format = "ghostty-vt-0".to_owned();
    entry(
        &mut unreadable_snapshot,
        1,
        1,
        2,
        &encode_snapshot_file(header_of_other_release, b"not this Release's snapshot"),
    );
    entry(
        &mut unreadable_snapshot,
        0,
        1,
        0,
        &journal::file(&header(1, 0, 80, 24), &events),
    );
    entry(&mut unreadable_snapshot, 3, 1, 2, b"");
    seeds.push(unreadable_snapshot);

    seeds
}
