//! A terminal whose program is gone can be put back the way its shell left
//! it: the main screen, with nothing half-received.

use neno_vt::{Screen, Terminal};

#[test]
fn leaving_the_alternate_screen_shows_the_main_screen_again() {
    let mut terminal = Terminal::new(30, 6).unwrap();
    terminal.write(b"$ echo before\r\nbefore\r\n$ vim notes\r\n");
    terminal.write(b"\x1b[?1049h\x1b[H\x1b[2Jinside the editor");
    assert_eq!(terminal.active_screen(), Screen::Alternate);

    terminal.leave_alternate_screen();

    assert_eq!(terminal.active_screen(), Screen::Primary);
    let text = terminal.screen_text().unwrap();
    assert!(
        text.contains("$ vim notes"),
        "the main screen shows:\n{text}"
    );
    assert!(!text.contains("inside the editor"), "still shows:\n{text}");
}

#[test]
fn leaving_the_alternate_screen_works_whichever_mode_entered_it() {
    for enter in [&b"\x1b[?47h"[..], b"\x1b[?1047h", b"\x1b[?1049h"] {
        let mut terminal = Terminal::new(30, 6).unwrap();
        terminal.write(b"$ less file\r\n");
        terminal.write(enter);
        terminal.write(b"a page of the file");
        assert_eq!(terminal.active_screen(), Screen::Alternate);

        terminal.leave_alternate_screen();

        assert_eq!(terminal.active_screen(), Screen::Primary, "{enter:?}");
        assert!(terminal.screen_text().unwrap().contains("$ less file"));
    }
}

#[test]
fn leaving_the_main_screen_changes_nothing() {
    let mut terminal = Terminal::new(30, 6).unwrap();
    terminal.write(b"$ echo hi\r\nhi\r\n$ ");
    let before = terminal.semantic_digest().unwrap();

    terminal.leave_alternate_screen();

    assert_eq!(terminal.semantic_digest().unwrap(), before);
}

/// What a terminal of the same size shows after `output`.
fn replayed(output: &[u8], cols: u16, rows: u16) -> Terminal {
    let mut terminal = Terminal::new(cols, rows).unwrap();
    terminal.write(output);
    terminal
}

#[test]
fn the_main_screen_output_recreates_the_shell_s_screen_and_scrollback() {
    let mut terminal = Terminal::new(30, 6).unwrap();
    for n in 0..20 {
        terminal.write(format!("$ echo {n}\r\n\x1b[1m{n}\x1b[0m\r\n").as_bytes());
    }
    terminal.write(b"\x1b]2;a title\x07$ ");
    let digest = terminal.semantic_digest().unwrap();

    let output = terminal.main_screen_output().unwrap();

    assert_eq!(terminal.semantic_digest().unwrap(), digest);
    let copy = replayed(&output, 30, 6);
    assert_eq!(copy.semantic_digest().unwrap(), digest);
    assert_eq!(copy.scrollback_rows(), terminal.scrollback_rows());
}

#[test]
fn the_main_screen_output_leaves_a_full_screen_program_behind() {
    let mut terminal = Terminal::new(30, 6).unwrap();
    terminal.write(b"$ echo before\r\nbefore\r\n$ vim notes\r\n");
    terminal.write(b"\x1b[?1049h\x1b[H\x1b[2Jinside the editor\x1b]2;vim\x07");

    let output = terminal.main_screen_output().unwrap();

    let copy = replayed(&output, 30, 6);
    assert_eq!(copy.active_screen(), Screen::Primary);
    let text = copy.screen_text().unwrap();
    assert!(text.contains("$ vim notes"), "the copy shows:\n{text}");
    assert!(
        !text.contains("inside the editor"),
        "the copy shows:\n{text}"
    );
}

#[test]
fn the_main_screen_output_leaves_out_a_half_received_sequence() {
    // Cut off in the middle of a title, a style, a UTF-8 character and a
    // clipboard write, on either screen.
    for (cut, alternate) in [
        (&b"\x1b]2;half a ti"[..], false),
        (b"\x1b[1", false),
        (b"\xe2\x82", false),
        (b"\x1b]52;c;aGVsbG", false),
        (b"\x1b]2;half a ti", true),
        (b"\xe2\x82", true),
    ] {
        let mut terminal = Terminal::new(30, 6).unwrap();
        terminal.write(b"$ ");
        let mut at_prompt = Terminal::new(30, 6).unwrap();
        at_prompt.write(b"$ ");
        if alternate {
            terminal.write(b"top\r\n\x1b[?1049h\x1b[2Jdrawing");
            at_prompt.write(b"top\r\n");
        }
        terminal.write(cut);

        let output = terminal.main_screen_output().unwrap();

        let mut copy = replayed(&output, 30, 6);
        let expected = at_prompt.main_screen_output().unwrap();
        assert_eq!(
            copy.semantic_digest().unwrap(),
            replayed(&expected, 30, 6).semantic_digest().unwrap(),
            "after {cut:?} (alternate screen: {alternate}) the copy shows:\n{}",
            copy.screen_text().unwrap()
        );
        // What follows is ordinary output, not the rest of the cut sequence.
        copy.write(b"ls");
        assert!(
            copy.screen_text().unwrap().ends_with("ls"),
            "after {cut:?}: {:?}",
            copy.screen_text().unwrap()
        );
    }
}
