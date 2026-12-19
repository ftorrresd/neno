//! A terminal's state can be carried to another terminal, as a libghostty-vt
//! snapshot or as plain terminal output, and a semantic digest tells whether
//! two terminals show the same thing.

use neno_vt::{Terminal, TerminalOptions};

/// A shell-like session: styled prompt lines, enough output to scroll, a
/// title, a working directory, bracketed paste on, and the cursor after a
/// half-typed command.
fn busy_terminal(cols: u16, rows: u16) -> Terminal {
    let mut terminal = Terminal::new(cols, rows).unwrap();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"\x1b]2;build on host\x07\x1b]7;file://host/home/me/src\x1b\\");
    for n in 0..60 {
        bytes.extend_from_slice(
            format!("\x1b[1;32m$\x1b[0m make step-{n}\r\n\x1b[33mwarning\x1b[0m: number {n}\r\n")
                .as_bytes(),
        );
    }
    bytes
        .extend_from_slice(b"a line long enough to wrap past the right margin of the terminal\r\n");
    bytes.extend_from_slice(b"\x1b[?2004h\x1b[1;32m$\x1b[0m git sta");
    terminal.write(&bytes);
    terminal
}

#[test]
fn a_terminal_restored_from_a_snapshot_matches_the_original() {
    let original = busy_terminal(40, 10);

    let snapshot = original.snapshot().unwrap();
    let restored = Terminal::from_snapshot(&snapshot, &TerminalOptions::default()).unwrap();

    assert_eq!(
        restored.screen_text().unwrap(),
        original.screen_text().unwrap()
    );
    assert_eq!(restored.scrollback_rows(), original.scrollback_rows());
    assert_eq!(
        restored.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

#[test]
fn a_snapshot_taken_mid_sequence_continues_the_sequence() {
    let mut original = Terminal::new(20, 4).unwrap();
    // Half of "set bold": the snapshot must remember the unfinished CSI.
    original.write(b"plain \x1b[1");

    let mut restored =
        Terminal::from_snapshot(&original.snapshot().unwrap(), &TerminalOptions::default())
            .unwrap();
    original.write(b"mbold");
    restored.write(b"mbold");

    assert_eq!(restored.screen_text().unwrap(), "plain bold");
    assert_eq!(
        restored.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

#[test]
fn a_damaged_snapshot_is_refused() {
    let snapshot = busy_terminal(40, 10).snapshot().unwrap();

    let truncated = &snapshot[..snapshot.len() / 2];
    assert!(Terminal::from_snapshot(truncated, &TerminalOptions::default()).is_err());
    assert!(Terminal::from_snapshot(b"not a snapshot", &TerminalOptions::default()).is_err());
}

#[test]
fn terminals_that_show_different_things_have_different_digests() {
    let digest_of = |bytes: &[u8]| {
        let mut terminal = Terminal::new(20, 4).unwrap();
        terminal.write(bytes);
        terminal.semantic_digest().unwrap()
    };

    let plain = digest_of(b"hello");
    assert_eq!(plain, digest_of(b"hello"));
    assert_ne!(plain, digest_of(b"hellO"), "different text");
    assert_ne!(plain, digest_of(b"\x1b[1mhello"), "different style");
    assert_ne!(
        plain,
        digest_of(b"hello\x1b[D"),
        "different cursor position"
    );
    assert_ne!(
        plain,
        digest_of(b"hello\x1b]2;title\x07"),
        "different title"
    );
    assert_ne!(plain, digest_of(b"hello\x1b[?2004h"), "different mode");
    assert_ne!(
        plain,
        digest_of(b"\r\nhello\x1b[A\x1b[A"),
        "text on another row"
    );
}

/// A new terminal of the same size, fed `original`'s plain terminal output.
fn replay_plain_output(original: &Terminal, cols: u16, rows: u16) -> Terminal {
    let mut replica = Terminal::new(cols, rows).unwrap();
    replica.write(&original.plain_terminal_output().unwrap());
    replica
}

#[test]
fn a_terminal_fed_the_plain_terminal_output_matches_the_original() {
    let original = busy_terminal(40, 10);

    let replica = replay_plain_output(&original, 40, 10);

    assert_eq!(
        replica.screen_text().unwrap(),
        original.screen_text().unwrap()
    );
    assert_eq!(replica.scrollback_rows(), original.scrollback_rows());
    assert_eq!(
        replica.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

#[test]
fn plain_terminal_output_keeps_blank_rows_colours_and_scroll_regions() {
    let mut original = Terminal::new(30, 8).unwrap();
    original.write(
        b"top\r\n\r\n\r\n\x1b[44m  blue  \x1b[0m\r\n\x1b]4;1;rgb:12/34/56\x1b\\\x1b]11;rgb:10/10/10\x1b\\\
          \x1b[2;6r\x1b[3;4H\x1b[4 q\x1b]8;;https://example.com\x1b\\link",
    );

    let replica = replay_plain_output(&original, 30, 8);

    assert_eq!(
        replica.screen_text().unwrap(),
        original.screen_text().unwrap()
    );
    assert_eq!(
        replica.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

#[test]
fn plain_terminal_output_ends_inside_an_unfinished_sequence_like_the_original() {
    let mut original = Terminal::new(20, 4).unwrap();
    original.write("plain \x1b[1".as_bytes());

    let mut replica = replay_plain_output(&original, 20, 4);
    original.write(b"mbold \xe2\x82");
    replica.write(b"mbold \xe2\x82");
    original.write(b"\xac");
    replica.write(b"\xac");

    assert_eq!(replica.screen_text().unwrap(), "plain bold \u{20ac}");
    assert_eq!(
        replica.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

#[test]
fn plain_terminal_output_shows_a_full_screen_program_but_not_what_is_behind_it() {
    let mut original = Terminal::new(30, 6).unwrap();
    original.write(b"$ ls\r\nfile\r\n$ vim\x1b[?1049h\x1b[H\x1b[2J~\r\n~\r\n\x1b[6;1H-- INSERT --");

    let mut replica = replay_plain_output(&original, 30, 6);

    assert_eq!(
        replica.screen_text().unwrap(),
        original.screen_text().unwrap()
    );
    assert_eq!(
        replica.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
    // Leaving the program shows the shell's screen again, which only the
    // original still has.
    original.write(b"\x1b[?1049l");
    replica.write(b"\x1b[?1049l");
    assert_eq!(original.screen_text().unwrap(), "$ ls\nfile\n$ vim");
    assert_ne!(
        replica.screen_text().unwrap(),
        original.screen_text().unwrap()
    );
}

/// Found by fuzzing (`crates/neno-fuzz`, target `terminal`): on the
/// alternate screen of a terminal that was narrowed, a row that wrapped
/// before a snapshot is resized differently in the restored terminal than
/// in the original, so a replica
/// that caught up by snapshot no longer agrees with the worker after the
/// Session widens. A libghostty-vt 1.1.0 behaviour neno can't change; the
/// fuzz target stops comparing a replica after such a resize. Run with
/// `--ignored` after moving the libghostty-vt pin: once this passes, drop
/// that exception in `crates/neno-fuzz/src/terminal.rs`.
#[test]
#[ignore = "libghostty-vt 1.1.0: a restored alternate screen resizes its wrapped rows differently"]
fn a_restored_alternate_screen_resizes_like_the_original() {
    let mut original = Terminal::new(80, 24).unwrap();
    original.write(b"\x1b[?1049h");
    original.resize(28, 24).unwrap();
    original.write(b"0123456789012345678901234567890123456789");
    let mut restored =
        Terminal::from_snapshot(&original.snapshot().unwrap(), &TerminalOptions::default())
            .unwrap();
    assert_eq!(
        restored.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );

    original.resize(40, 24).unwrap();
    restored.resize(40, 24).unwrap();

    assert_eq!(
        restored.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

/// Found by fuzzing (`crates/neno-fuzz`, target `terminal`, input
/// `replica-after-growing-over-the-restored-screen-and-shrinking`): a
/// restored snapshot left libghostty-vt's viewport pin on the row at the top
/// of the screen it was taken of. Once the screen grew over that row and was
/// cleared, shrinking it kept the blank row with the pin and pushed the rows
/// above into the scrollback, where the worker's terminal trimmed them.
#[test]
fn a_restored_terminal_that_grows_and_shrinks_trims_like_the_original() {
    let mut original = Terminal::new(80, 3).unwrap();
    original.write(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9");
    let mut restored =
        Terminal::from_snapshot(&original.snapshot().unwrap(), &TerminalOptions::default())
            .unwrap();

    for terminal in [&mut original, &mut restored] {
        terminal.resize(80, 10).unwrap();
        terminal.write(b"\x1b[H\x1b[J");
        terminal.resize(80, 5).unwrap();
    }

    assert_eq!(original.scrollback_rows(), 0);
    assert_eq!(restored.scrollback_rows(), 0);
    assert_eq!(
        restored.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

/// The same pin, left where a Client scrolled back to before it went down
/// to the live screen again.
#[test]
fn a_terminal_scrolled_back_and_down_trims_like_one_that_never_scrolled() {
    let mut original = Terminal::new(80, 3).unwrap();
    let mut scrolled = Terminal::new(80, 3).unwrap();
    for terminal in [&mut original, &mut scrolled] {
        terminal.write(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9");
    }
    scrolled.scroll_viewport(-1);
    scrolled.scroll_viewport_to_bottom();

    for terminal in [&mut original, &mut scrolled] {
        terminal.resize(80, 10).unwrap();
        terminal.write(b"\x1b[H\x1b[J");
        terminal.resize(80, 5).unwrap();
    }

    assert_eq!(scrolled.scrollback_rows(), 0);
    assert_eq!(
        scrolled.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

/// Nine numbered lines on a 3-row terminal: six rows of scrollback.
const NINE_LINES: &[u8] = b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9";

/// Resizing while scrolled back parks the pin too, and keeps the viewport
/// scrolled back: the screen shows what the window would show if it had
/// never scrolled, once it scrolls down again.
#[test]
fn a_resize_keeps_a_scrolled_back_viewport_scrolled_back() {
    let mut original = Terminal::new(80, 3).unwrap();
    let mut scrolled = Terminal::new(80, 3).unwrap();
    for terminal in [&mut original, &mut scrolled] {
        terminal.write(NINE_LINES);
    }
    scrolled.scroll_viewport(-2);

    for terminal in [&mut original, &mut scrolled] {
        terminal.resize(70, 2).unwrap();
    }

    assert!(!scrolled.viewport_at_bottom());
    scrolled.scroll_viewport_to_bottom();
    assert_eq!(
        scrolled.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

/// The pin at the top of a scrolled-back viewport, pulled onto the screen
/// when it grows, stopped a later shrink the same way.
#[test]
fn a_terminal_resized_while_scrolled_back_trims_like_one_that_never_scrolled() {
    let mut original = Terminal::new(80, 3).unwrap();
    let mut scrolled = Terminal::new(80, 3).unwrap();
    for terminal in [&mut original, &mut scrolled] {
        terminal.write(NINE_LINES);
    }
    scrolled.scroll_viewport(-1);

    for terminal in [&mut original, &mut scrolled] {
        terminal.resize(80, 10).unwrap();
        terminal.write(b"\x1b[H\x1b[J");
        terminal.resize(80, 5).unwrap();
    }
    scrolled.scroll_viewport_to_bottom();

    assert_eq!(scrolled.scrollback_rows(), 0);
    assert_eq!(
        scrolled.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}

/// With one row of scrollback a restored terminal's pin, on the screen's
/// first row, can't be parked (see `Terminal::park_viewport_pin`): once
/// the screen grows over that row and is cleared, shrinking it to a single
/// row keeps the row with the pin and pushes the one above into the
/// scrollback. A libghostty-vt 1.1.0 behaviour neno can't reach through its
/// API; the fuzz target `terminal` stops comparing a replica that is
/// resized in this state. Run with `--ignored` after moving the
/// libghostty-vt pin.
#[test]
#[ignore = "libghostty-vt 1.1.0: a restored pin with one row of scrollback can't be parked"]
fn a_restored_terminal_with_one_row_of_scrollback_trims_like_the_original() {
    let mut original = Terminal::new(80, 3).unwrap();
    original.write(b"1\r\n2\r\n3\r\n4");
    let mut restored =
        Terminal::from_snapshot(&original.snapshot().unwrap(), &TerminalOptions::default())
            .unwrap();

    for terminal in [&mut original, &mut restored] {
        terminal.resize(80, 4).unwrap();
        terminal.write(b"\x1b[H\x1b[J");
        terminal.resize(80, 1).unwrap();
    }

    assert_eq!(
        restored.semantic_digest().unwrap(),
        original.semantic_digest().unwrap()
    );
}
