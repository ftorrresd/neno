//! A terminal created through the safe wrapper parses bytes like a real
//! terminal, and its screen can be read back as text.

use neno_vt::Terminal;

#[test]
fn a_terminal_shows_the_bytes_written_to_it() {
    let mut terminal = Terminal::new(20, 5).expect("terminal");

    terminal.write(b"hello\r\nworld");

    assert_eq!(terminal.screen_text().expect("screen text"), "hello\nworld");
}

#[test]
fn escape_sequences_act_on_the_screen_instead_of_appearing_on_it() {
    let mut terminal = Terminal::new(20, 5).expect("terminal");

    // Print "abc", move the cursor two columns left, erase to the end of the
    // line, then print "X".
    terminal.write(b"abc\x1b[2D\x1b[KX");

    assert_eq!(terminal.screen_text().expect("screen text"), "aX");
}

#[test]
fn long_lines_wrap_at_the_terminal_width() {
    let mut terminal = Terminal::new(5, 3).expect("terminal");

    terminal.write(b"abcdefgh");

    assert_eq!(terminal.screen_text().expect("screen text"), "abcde\nfgh");
}

#[test]
fn the_snapshot_format_names_the_library_release_and_snapshot_version() {
    // The pinned release is vt-1.1.0, which writes snapshot envelope version 1.
    assert_eq!(neno_vt::library_version(), "1.1.0");
    assert_eq!(neno_vt::snapshot_format(), "ghostty-vt-1.1.0/snapshot-v1");
}

#[test]
fn the_title_programs_set_can_be_read_back() {
    let mut terminal = Terminal::new(20, 5).expect("terminal");
    assert_eq!(terminal.title(), None);

    // OSC 2 with BEL, then OSC 0 with ST.
    terminal.write(b"\x1b]2;vim notes.txt\x07");
    assert_eq!(terminal.title().as_deref(), Some("vim notes.txt"));
    terminal.write(b"\x1b]0;~/src \xe2\x9c\x93\x1b\\");
    assert_eq!(terminal.title().as_deref(), Some("~/src \u{2713}"));

    // An empty title is no title.
    terminal.write(b"\x1b]2;\x07");
    assert_eq!(terminal.title(), None);
    assert_eq!(terminal.screen_text().expect("screen text"), "");
}

#[test]
fn the_screen_text_is_the_screen_and_the_scrollback_is_apart() {
    let mut terminal = Terminal::new(20, 3).expect("terminal");

    terminal.write(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");

    assert_eq!(
        terminal.screen_text().expect("screen text"),
        "three\nfour\nfive"
    );
    assert_eq!(
        terminal.text_with_scrollback().expect("all the text"),
        "one\ntwo\nthree\nfour\nfive"
    );
}
