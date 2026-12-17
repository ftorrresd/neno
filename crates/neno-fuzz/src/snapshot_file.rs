//! A snapshot file (`neno_server::saved::snapshot`), and the libghostty-vt
//! snapshot inside it.
//!
//! Input: a flags byte, then
//!
//! - with bit 0 clear, a snapshot file, read with `decode_snapshot_file`
//!   (bit 1 first makes its header agree with its data,
//!   [`crate::repair::snapshot`]);
//! - with bit 0 set, a libghostty-vt snapshot, which the target writes into
//!   a snapshot file and reads back unchanged. The fuzzer can't get far
//!   through zlib and a CRC; this way it reaches libghostty-vt's snapshot
//!   reader.
//!
//! A snapshot that reads is restored like Recovery restores it. A restored
//! terminal must take a snapshot that restores to the same screen, and its
//! main screen must export.

use neno_server::saved::snapshot::{
    SNAPSHOT_FORMAT, SnapshotHeader, decode_snapshot_file, encode_snapshot_file,
};
use neno_vt::{Terminal, TerminalOptions};

use crate::input::Input;
use crate::repair;

pub fn run(data: &[u8]) {
    let mut input = Input::new(data);
    let flags = input.byte();
    let rest = input.rest();
    let snapshot = if flags & 1 != 0 {
        let file = encode_snapshot_file(header(80, 24), rest);
        let (_, snapshot) = decode_snapshot_file(&file).expect("a snapshot file just written");
        assert_eq!(snapshot, rest, "a snapshot file that doesn't read back");
        snapshot
    } else {
        let file = if flags & 2 != 0 {
            repair::snapshot(rest)
        } else {
            rest.to_vec()
        };
        match decode_snapshot_file(&file) {
            Ok((header, snapshot)) if header.snapshot_format == neno_vt::snapshot_format() => {
                snapshot
            }
            _ => return,
        }
    };
    restore(&snapshot);
}

/// Restores a terminal from `snapshot`, if it reads, and checks it.
pub fn restore(snapshot: &[u8]) {
    let options = TerminalOptions::default();
    let Ok(mut terminal) = Terminal::from_snapshot(snapshot, &options) else {
        return;
    };
    let again = terminal
        .snapshot()
        .expect("a snapshot of a restored terminal");
    let restored = Terminal::from_snapshot(&again, &options)
        .expect("a snapshot of a restored terminal that doesn't restore");
    assert_eq!(
        restored.semantic_digest().ok(),
        terminal.semantic_digest().ok(),
        "a restored terminal's snapshot restores to another screen"
    );
    let _ = terminal.plain_terminal_output();
    let _ = terminal.main_screen_output();
}

/// A snapshot file's header; sizes and checksums are filled in when
/// written.
pub fn header(cols: u16, rows: u16) -> SnapshotHeader {
    SnapshotHeader {
        format: SNAPSHOT_FORMAT,
        session_id: "0123456789abcdef0123456789abcdef".to_owned(),
        release_id: "0.1.0-fuzz".to_owned(),
        snapshot_format: neno_vt::snapshot_format().to_owned(),
        generation: 1,
        sequence: 5,
        cols,
        rows,
        compression: "zlib".to_owned(),
        len: 0,
        compressed_len: 0,
        crc32: 0,
        created_at: 1_765_000_000,
    }
}

/// libghostty-vt snapshots of terminals that were shown shell output:
/// part of it, all of it, cut inside an escape sequence, on the alternate
/// screen, with scrollback.
pub fn terminal_snapshots() -> Vec<Vec<u8>> {
    let output = crate::journal::SHELL_OUTPUT;
    let mut snapshots = Vec::new();
    for (cols, rows, written) in [
        (80, 24, &output[..]),
        (80, 24, &output[..4]),
        (20, 5, &output[..]),
        (132, 43, &output[..5]),
    ] {
        let mut terminal = Terminal::new(cols, rows).expect("a terminal");
        for bytes in written {
            terminal.write(bytes);
        }
        snapshots.push(terminal.snapshot().expect("a snapshot"));
    }
    let mut scrolled = Terminal::new(40, 10).expect("a terminal");
    for line in 0..200 {
        scrolled.write(format!("\x1b[3{}mline {line}\x1b[m\r\n", line % 8).as_bytes());
    }
    snapshots.push(scrolled.snapshot().expect("a snapshot"));
    snapshots
}

pub fn seeds() -> Vec<Vec<u8>> {
    let mut seeds = Vec::new();
    for snapshot in terminal_snapshots() {
        seeds.push([&[1][..], &snapshot].concat());
        seeds.push([&[0][..], &encode_snapshot_file(header(80, 24), &snapshot)].concat());
    }
    let snapshot = &terminal_snapshots()[0];
    let file = encode_snapshot_file(header(80, 24), snapshot);
    seeds.push([&[0][..], &file[..file.len() / 2]].concat());
    seeds.push([&[2][..], &file[..file.len() - 1]].concat());
    seeds
}
