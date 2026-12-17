//! What a terminal refuses: sizes beyond what neno uses, and damaged
//! snapshots, before libghostty-vt allocates for them (found by fuzzing,
//! see `crates/neno-fuzz`).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use neno_vt::{Error, MAX_CELLS, Terminal, TerminalOptions};

/// The system allocator, noting the largest block the current thread asks
/// for while [`largest_allocation`] watches it. libghostty-vt allocates
/// through Rust's global allocator.
struct Watching;

thread_local! {
    static LARGEST: Cell<Option<usize>> = const { Cell::new(None) };
}

fn note(size: usize) {
    LARGEST.with(|largest| {
        if let Some(seen) = largest.get() {
            largest.set(Some(seen.max(size)));
        }
    });
}

// SAFETY: every call is passed on to `System` unchanged.
unsafe impl GlobalAlloc for Watching {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        // SAFETY: the caller's guarantees hold for `System` too.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note(new_size);
        // SAFETY: as for `dealloc`, and `new_size` is the caller's.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Watching = Watching;

/// The largest block allocated on this thread while `f` runs.
fn largest_allocation<T>(f: impl FnOnce() -> T) -> (T, usize) {
    LARGEST.with(|largest| largest.set(Some(0)));
    let result = f();
    let largest = LARGEST.with(|largest| largest.take()).unwrap();
    (result, largest)
}

#[test]
fn a_terminal_larger_than_max_cells_is_refused() {
    assert_eq!(
        Terminal::new(MAX_CELLS + 1, 24).err(),
        Some(Error::InvalidValue)
    );
    assert_eq!(Terminal::new(80, u16::MAX).err(), Some(Error::InvalidValue));
    assert!(Terminal::new(MAX_CELLS, MAX_CELLS).is_ok());
}

/// libghostty-vt left a terminal it failed to resize unusable: the next
/// write crashed the process.
#[test]
fn a_resize_beyond_max_cells_is_refused_and_the_terminal_still_works() {
    let mut terminal = Terminal::new(80, 24).unwrap();

    assert_eq!(
        terminal.resize(u16::MAX, u16::MAX),
        Err(Error::InvalidValue)
    );
    assert_eq!(terminal.resize(MAX_CELLS + 1, 1), Err(Error::InvalidValue));
    assert_eq!(terminal.resize(1, MAX_CELLS + 1), Err(Error::InvalidValue));

    assert_eq!(terminal.size(), (80, 24));
    terminal.write(b"still here\r\n");
    assert!(terminal.screen_text().unwrap().contains("still here"));
    terminal.resize(MAX_CELLS, 2).unwrap();
}

fn snapshot() -> Vec<u8> {
    let mut terminal = Terminal::new(80, 24).unwrap();
    terminal.write(b"\x1b[1;31mhello\x1b[m world\r\n$ \x1b[");
    terminal.snapshot().unwrap()
}

/// The records of a libghostty-vt snapshot: (offset, tag, payload length).
fn records(snapshot: &[u8]) -> Vec<(usize, u16, usize)> {
    let mut records = Vec::new();
    let mut at = 10;
    while at + 10 <= snapshot.len() {
        let tag = u16::from_le_bytes(snapshot[at..at + 2].try_into().unwrap());
        let len = u32::from_le_bytes(snapshot[at + 2..at + 6].try_into().unwrap()) as usize;
        records.push((at, tag, len));
        at += 10 + len;
    }
    records
}

fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x82f6_3b78
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Gives the record at `at` a checksum that matches its contents.
fn fix_crc(snapshot: &mut [u8], at: usize, len: usize) {
    let mut covered = snapshot[at..at + 6].to_vec();
    covered.extend_from_slice(&snapshot[at + 10..at + 10 + len]);
    let crc = crc32c(&covered);
    snapshot[at + 6..at + 10].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn an_intact_snapshot_still_restores() {
    let snapshot = snapshot();
    let records = records(&snapshot);
    assert_eq!(
        records.first().map(|r| r.1),
        Some(1),
        "starts with TERMINAL"
    );
    assert_eq!(records.last().map(|r| r.1), Some(6), "ends with FINISH");

    let restored = Terminal::from_snapshot(&snapshot, &TerminalOptions::default()).unwrap();
    assert!(restored.screen_text().unwrap().contains("hello world"));
}

/// libghostty-vt reads a record's payload, and acts on the sizes in it,
/// before it checks the record's CRC32C: a damaged size made it allocate
/// gigabytes.
#[test]
fn a_record_that_fails_its_checksum_is_refused() {
    let snapshot = snapshot();
    for (at, _, len) in records(&snapshot) {
        let payload = [at + 10, at + 10 + len / 2];
        for offset in std::iter::once(at + 6).chain(payload.into_iter().filter(|_| len > 0)) {
            let mut damaged = snapshot.clone();
            damaged[offset] ^= 0x10;
            let (restored, largest) = largest_allocation(|| {
                Terminal::from_snapshot(&damaged, &TerminalOptions::default())
            });
            assert!(restored.is_err(), "a damaged byte at {offset} was accepted");
            assert!(largest < 16 << 20, "it allocated {largest} bytes");
        }
    }
}

/// A damaged length made libghostty-vt allocate it before finding out.
#[test]
fn a_record_longer_than_the_snapshot_is_refused_before_anything_large_is_allocated() {
    let snapshot = snapshot();
    for (at, _, len) in records(&snapshot) {
        for claimed in [0x0800_0000u32, u32::MAX] {
            let mut damaged = snapshot.clone();
            damaged[at + 2..at + 6].copy_from_slice(&claimed.to_le_bytes());
            let covered = len.min(damaged.len() - at - 10);
            fix_crc(&mut damaged, at, covered);
            let (restored, largest) = largest_allocation(|| {
                Terminal::from_snapshot(&damaged, &TerminalOptions::default())
            });
            assert!(restored.is_err());
            assert!(
                largest < 16 << 20,
                "a record claiming {claimed} bytes made it allocate {largest} bytes"
            );
        }
    }
}

/// Found by fuzzing: a TERMINAL record, damaged inside a snapshot that
/// otherwise reads, made libghostty-vt ask for 2.27 GB before it checked
/// the record's CRC32C.
#[test]
fn a_damaged_record_cannot_make_it_allocate_gigabytes() {
    let input =
        include_bytes!("../../../fuzz/regressions/snapshot_file/terminal-record-asking-for-2-gib");
    let (restored, largest) =
        largest_allocation(|| Terminal::from_snapshot(&input[1..], &TerminalOptions::default()));
    assert!(restored.is_err());
    assert!(largest < 16 << 20, "it allocated {largest} bytes");
}

#[test]
fn a_snapshot_cut_before_its_last_record_is_refused() {
    let snapshot = snapshot();
    let (finish, _, _) = *records(&snapshot).last().unwrap();
    for len in [0, 9, 10, 11, finish, finish + 9] {
        assert!(
            Terminal::from_snapshot(&snapshot[..len], &TerminalOptions::default()).is_err(),
            "{len} bytes were accepted"
        );
    }
}

#[test]
fn a_snapshot_of_a_terminal_larger_than_max_cells_is_refused() {
    let snapshot = snapshot();
    let (at, tag, len) = records(&snapshot)[0];
    assert_eq!(tag, 1);
    for (cols, rows) in [(MAX_CELLS + 1, 24), (80, u16::MAX)] {
        let mut large = snapshot.clone();
        large[at + 10..at + 12].copy_from_slice(&cols.to_le_bytes());
        large[at + 12..at + 14].copy_from_slice(&rows.to_le_bytes());
        fix_crc(&mut large, at, len);
        assert!(
            Terminal::from_snapshot(&large, &TerminalOptions::default()).is_err(),
            "{cols}x{rows} was accepted"
        );
    }
}
