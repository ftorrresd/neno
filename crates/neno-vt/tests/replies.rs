//! A terminal with side effects on answers programs' queries the way a
//! Session's worker must (ADR 0006): replies come out of `take_replies`, for
//! the caller to write to the PTY. With side effects off, as in a Client's
//! replica, nothing answers.

use neno_vt::{
    Appearance, CellSize, ClipboardContent, ClipboardLocation, ClipboardWrite, DefaultColors, Rgb,
    Terminal,
};

fn answering(cols: u16, rows: u16) -> Terminal {
    let mut terminal = Terminal::new(cols, rows).unwrap();
    terminal.set_side_effects(true).unwrap();
    terminal
}

fn reply_to(terminal: &mut Terminal, query: &[u8]) -> String {
    terminal.write(query);
    String::from_utf8(terminal.take_replies()).unwrap()
}

#[test]
fn device_attributes_are_answered() {
    let mut terminal = answering(80, 24);

    assert_eq!(reply_to(&mut terminal, b"\x1b[c"), "\x1b[?62;22c");
    assert_eq!(reply_to(&mut terminal, b"\x1b[>c"), "\x1b[>1;0;0c");
}

#[test]
fn a_replica_with_side_effects_off_answers_nothing() {
    let mut terminal = Terminal::new(80, 24).unwrap();

    assert_eq!(reply_to(&mut terminal, b"\x1b[c\x1b[6n\x1b]11;?\x07"), "");
}

fn colors() -> DefaultColors {
    let mut palette = [Rgb::new(0, 0, 0); 256];
    for (index, entry) in palette.iter_mut().enumerate() {
        *entry = Rgb::new(index as u8, 0x80, 255 - index as u8);
    }
    DefaultColors {
        foreground: Rgb::new(0xc0, 0xca, 0xf5),
        background: Rgb::new(0x1a, 0x1b, 0x26),
        cursor: Some(Rgb::new(0xff, 0x88, 0x00)),
        palette: Some(palette),
    }
}

#[test]
fn colour_queries_are_answered_from_the_default_colours() {
    let mut terminal = answering(80, 24);
    terminal.set_default_colors(&colors()).unwrap();

    assert_eq!(
        reply_to(&mut terminal, b"\x1b]11;?\x07"),
        "\x1b]11;rgb:1a1a/1b1b/2626\x07"
    );
    assert_eq!(
        reply_to(&mut terminal, b"\x1b]10;?\x1b\\"),
        "\x1b]10;rgb:c0c0/caca/f5f5\x1b\\"
    );
    assert_eq!(
        reply_to(&mut terminal, b"\x1b]12;?\x07"),
        "\x1b]12;rgb:ffff/8888/0000\x07"
    );
    assert_eq!(
        reply_to(&mut terminal, b"\x1b]4;1;?\x07"),
        "\x1b]4;1;rgb:0101/8080/fefe\x07"
    );
}

#[test]
fn without_default_colours_background_queries_get_no_reply() {
    let mut terminal = answering(80, 24);

    assert_eq!(reply_to(&mut terminal, b"\x1b]11;?\x07"), "");
}

#[test]
fn colours_a_program_set_outlive_new_defaults() {
    let mut terminal = answering(80, 24);
    terminal.set_default_colors(&colors()).unwrap();
    terminal.write(b"\x1b]11;#010203\x07");

    let mut other = colors();
    other.background = Rgb::new(0xff, 0xff, 0xff);
    terminal.set_default_colors(&other).unwrap();

    assert_eq!(
        reply_to(&mut terminal, b"\x1b]11;?\x07"),
        "\x1b]11;rgb:0101/0202/0303\x07"
    );
}

#[test]
fn light_or_dark_is_answered_once_set() {
    let mut terminal = answering(80, 24);
    assert_eq!(reply_to(&mut terminal, b"\x1b[?996n"), "");

    terminal.set_appearance(Some(Appearance::Dark));
    assert_eq!(reply_to(&mut terminal, b"\x1b[?996n"), "\x1b[?997;1n");

    terminal.set_appearance(Some(Appearance::Light));
    assert_eq!(reply_to(&mut terminal, b"\x1b[?996n"), "\x1b[?997;2n");
}

#[test]
fn a_colour_change_is_reported_only_to_programs_that_asked() {
    let mut terminal = answering(80, 24);
    terminal.set_appearance(Some(Appearance::Light));

    terminal.report_color_change();
    assert_eq!(terminal.take_replies(), b"");

    terminal.write(b"\x1b[?2031h");
    terminal.report_color_change();
    assert_eq!(terminal.take_replies(), b"\x1b[?997;2n");
}

#[test]
fn size_queries_are_answered_once_the_cell_size_is_known() {
    let mut terminal = answering(100, 30);
    assert_eq!(reply_to(&mut terminal, b"\x1b[16t"), "");

    terminal
        .set_cell_size(Some(CellSize {
            width: 9,
            height: 18,
        }))
        .unwrap();

    assert_eq!(reply_to(&mut terminal, b"\x1b[16t"), "\x1b[6;18;9t");
    assert_eq!(reply_to(&mut terminal, b"\x1b[14t"), "\x1b[4;540;900t");
    assert_eq!(reply_to(&mut terminal, b"\x1b[18t"), "\x1b[8;30;100t");
}

#[test]
fn a_new_cell_size_is_reported_to_programs_that_asked_for_size_reports() {
    let mut terminal = answering(100, 30);
    let cell = |width, height| Some(CellSize { width, height });
    terminal.set_cell_size(cell(9, 18)).unwrap();
    terminal.write(b"\x1b[?2048h");
    terminal.take_replies();

    terminal.set_cell_size(cell(10, 20)).unwrap();

    assert_eq!(terminal.take_replies(), b"\x1b[48;30;100;600;1000t");
}

#[test]
fn the_cursor_position_is_answered() {
    let mut terminal = answering(80, 24);

    assert_eq!(reply_to(&mut terminal, b"\x1b[5;7H\x1b[6n"), "\x1b[5;7R");
}

#[test]
fn clipboard_writes_are_recorded() {
    let mut terminal = answering(80, 24);

    terminal.write(b"\x1b]52;c;aGVsbG8=\x07\x1b]52;p;\x07");

    assert_eq!(
        terminal.take_clipboard_writes(),
        [
            ClipboardWrite {
                location: ClipboardLocation::Standard,
                contents: vec![ClipboardContent {
                    mime: "text/plain".to_owned(),
                    data: b"hello".to_vec(),
                }],
            },
            ClipboardWrite {
                location: ClipboardLocation::Primary,
                contents: Vec::new(),
            },
        ]
    );
    assert!(terminal.take_clipboard_writes().is_empty());
}

#[test]
fn clipboard_reads_get_no_reply() {
    let mut terminal = answering(80, 24);

    assert_eq!(reply_to(&mut terminal, b"\x1b]52;c;?\x07"), "");
    assert!(terminal.take_clipboard_writes().is_empty());
}

#[test]
fn a_replica_records_no_clipboard_writes() {
    let mut terminal = Terminal::new(80, 24).unwrap();

    terminal.write(b"\x1b]52;c;aGVsbG8=\x07");

    assert!(terminal.take_clipboard_writes().is_empty());
}

#[test]
fn turning_side_effects_off_stops_the_answers() {
    let mut terminal = answering(80, 24);
    terminal.set_side_effects(false).unwrap();

    assert_eq!(reply_to(&mut terminal, b"\x1b[c"), "");
}
