//! neno's terminals keep 20,000 lines of scrollback and track unfinished
//! escape sequences from the first byte, so a snapshot can be taken at any
//! moment.

use neno_vt::{Error, Terminal, TerminalOptions};

fn write_numbered_lines(terminal: &mut Terminal, count: usize) {
    let mut bytes = Vec::new();
    for n in 0..count {
        bytes.extend_from_slice(format!("line {n}\r\n").as_bytes());
    }
    terminal.write(&bytes);
}

#[test]
fn a_terminal_keeps_twenty_thousand_lines_of_scrollback_by_default() {
    let mut terminal = Terminal::new(80, 24).unwrap();

    write_numbered_lines(&mut terminal, 30_000);

    // libghostty-vt never keeps more than the limit, and prunes a whole page
    // (about 560 rows at 80 columns) at a time.
    let kept = terminal.scrollback_rows();
    assert!(
        (19_000..=20_000).contains(&kept),
        "kept {kept} rows of scrollback"
    );
}

#[test]
fn the_scrollback_limit_is_an_option() {
    let options = TerminalOptions {
        scrollback_lines: 2_000,
        ..TerminalOptions::default()
    };
    let mut terminal = Terminal::with_options(80, 24, &options).unwrap();

    write_numbered_lines(&mut terminal, 5_000);

    let kept = terminal.scrollback_rows();
    assert!((1_000..=2_000).contains(&kept), "kept {kept} rows");
}

#[test]
fn a_snapshot_can_be_taken_in_the_middle_of_an_escape_sequence() {
    let mut terminal = Terminal::new(80, 24).unwrap();

    // The start of a title sequence, its end not yet written.
    terminal.write(b"prompt$ \x1b]2;half a ti");

    assert!(terminal.snapshot().is_ok());
}

#[test]
fn without_continuation_tracking_a_mid_sequence_snapshot_fails() {
    let options = TerminalOptions {
        continuation_max_bytes: 0,
        ..TerminalOptions::default()
    };
    let mut terminal = Terminal::with_options(80, 24, &options).unwrap();

    terminal.write(b"prompt$ \x1b]2;half a ti");

    assert_eq!(terminal.snapshot(), Err(Error::InvalidValue));
}

#[test]
fn a_resized_terminal_wraps_at_its_new_width() {
    let mut terminal = Terminal::new(80, 24).unwrap();

    terminal.resize(5, 3).unwrap();
    terminal.write(b"abcdefgh");

    assert_eq!(terminal.screen_text().unwrap(), "abcde\nfgh");
}
