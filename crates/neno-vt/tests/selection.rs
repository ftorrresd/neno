//! Selecting text with the pointer, copying it out, and encoding pasted
//! text: what a Client does with its replica terminal (ticket 24).

use std::time::Duration;

use neno_vt::{ClickSettings, PointerAt, RenderState, SelectionLayout, Terminal, encode_paste};

const CELL_WIDTH: u32 = 10;
const CELL_HEIGHT: u32 = 20;

fn terminal(text: &str) -> Terminal {
    let mut terminal = Terminal::new(20, 4).unwrap();
    terminal.write(text.as_bytes());
    terminal
}

/// The pointer over the right half of cell (`col`, `row`): a drag that
/// ends there takes in the cell.
fn at(col: u16, row: u16) -> PointerAt {
    PointerAt {
        col,
        row,
        x: f64::from(u32::from(col) * CELL_WIDTH + CELL_WIDTH * 3 / 4),
        y: f64::from(u32::from(row) * CELL_HEIGHT + CELL_HEIGHT / 2),
    }
}

/// The pointer over the left half of cell (`col`, `row`).
fn at_left(col: u16, row: u16) -> PointerAt {
    PointerAt {
        x: f64::from(u32::from(col) * CELL_WIDTH + CELL_WIDTH / 4),
        ..at(col, row)
    }
}

fn layout() -> SelectionLayout {
    SelectionLayout {
        columns: 20,
        cell_width: CELL_WIDTH,
        padding_left: 0,
        height: 4 * CELL_HEIGHT,
    }
}

fn clicks() -> ClickSettings {
    ClickSettings {
        repeat_interval: Duration::from_millis(500),
        repeat_distance: f64::from(CELL_WIDTH),
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Clicks `count` times at (`col`, `row`), 100 ms apart from `start`.
fn click(terminal: &mut Terminal, col: u16, row: u16, start: Duration, count: u32) -> u8 {
    let mut clicks_seen = 0;
    for n in 0..count {
        clicks_seen = terminal
            .select_press(at(col, row), start + ms(100) * n, &clicks())
            .unwrap();
        terminal.select_release(Some((col, row)));
    }
    clicks_seen
}

#[test]
fn dragging_selects_the_text_between_the_press_and_the_pointer() {
    let mut terminal = terminal("hello world\r\nsecond line");

    assert_eq!(
        terminal.select_press(at_left(0, 0), ms(0), &clicks()),
        Ok(1)
    );
    assert!(!terminal.has_selection(), "a press alone selects nothing");
    terminal.select_drag(at(4, 0), &layout(), false).unwrap();
    terminal.select_release(Some((4, 0)));

    assert!(terminal.has_selection());
    assert_eq!(terminal.selection_text().unwrap().as_deref(), Some("hello"));
}

#[test]
fn a_selection_over_several_rows_copies_them_as_lines() {
    let mut terminal = terminal("hello world\r\nsecond line");

    terminal
        .select_press(at_left(6, 0), ms(0), &clicks())
        .unwrap();
    terminal.select_drag(at(5, 1), &layout(), false).unwrap();

    assert_eq!(
        terminal.selection_text().unwrap().as_deref(),
        Some("world\nsecond")
    );
}

#[test]
fn dragging_backwards_selects_the_same_text() {
    let mut terminal = terminal("hello world");

    terminal.select_press(at(10, 0), ms(0), &clicks()).unwrap();
    terminal
        .select_drag(at_left(6, 0), &layout(), false)
        .unwrap();

    assert_eq!(terminal.selection_text().unwrap().as_deref(), Some("world"));
}

#[test]
fn a_double_click_selects_a_word() {
    let mut terminal = terminal("hello world\r\nsecond line");

    assert_eq!(click(&mut terminal, 8, 0, ms(0), 2), 2);

    assert_eq!(terminal.selection_text().unwrap().as_deref(), Some("world"));
}

#[test]
fn a_triple_click_selects_a_line() {
    let mut terminal = terminal("hello world\r\nsecond line");

    assert_eq!(click(&mut terminal, 2, 1, ms(0), 3), 3);

    assert_eq!(
        terminal.selection_text().unwrap().as_deref(),
        Some("second line")
    );
}

#[test]
fn a_double_click_and_drag_selects_whole_words() {
    let mut terminal = terminal("one two three four");

    click(&mut terminal, 5, 0, ms(0), 1);
    terminal.select_press(at(5, 0), ms(100), &clicks()).unwrap();
    terminal.select_drag(at(9, 0), &layout(), false).unwrap();

    assert_eq!(
        terminal.selection_text().unwrap().as_deref(),
        Some("two three")
    );
}

#[test]
fn clicks_too_far_apart_in_time_start_over() {
    let mut terminal = terminal("hello world");

    click(&mut terminal, 8, 0, ms(0), 1);
    let count = terminal.select_press(at(8, 0), ms(900), &clicks()).unwrap();

    assert_eq!(count, 1);
    assert!(!terminal.has_selection());
}

#[test]
fn a_single_click_clears_the_selection() {
    let mut terminal = terminal("hello world");
    click(&mut terminal, 8, 0, ms(0), 2);
    assert!(terminal.has_selection());

    click(&mut terminal, 2, 0, ms(5_000), 1);

    assert!(!terminal.has_selection());
    assert_eq!(terminal.selection_text().unwrap(), None);
}

#[test]
fn a_drag_without_a_press_selects_nothing() {
    let mut terminal = terminal("hello world");

    terminal.select_drag(at(4, 0), &layout(), false).unwrap();

    assert!(!terminal.has_selection());
}

#[test]
fn a_rectangular_drag_selects_a_block() {
    let mut terminal = terminal("abcdef\r\nghijkl\r\nmnopqr");

    terminal
        .select_press(at_left(1, 0), ms(0), &clicks())
        .unwrap();
    terminal.select_drag(at(3, 2), &layout(), true).unwrap();

    assert_eq!(
        terminal.selection_text().unwrap().as_deref(),
        Some("bcd\nhij\nnop")
    );
}

#[test]
fn the_selection_can_be_cleared() {
    let mut terminal = terminal("hello world");
    click(&mut terminal, 8, 0, ms(0), 2);

    terminal.clear_selection();

    assert!(!terminal.has_selection());
}

#[test]
fn the_selected_cells_are_marked_for_drawing() {
    let mut terminal = terminal("hello world\r\nsecond line");
    let mut state = RenderState::new().unwrap();
    state.update(&mut terminal).unwrap();
    state.clean();

    click(&mut terminal, 8, 0, ms(0), 2);
    state.update(&mut terminal).unwrap();

    let mut rows = state.rows().unwrap();
    let mut selections = Vec::new();
    while rows.next().is_some() {
        selections.push(rows.selection());
    }
    assert_eq!(selections, vec![Some((6, 10)), None, None, None]);
}

#[test]
fn a_selection_survives_output_below_it() {
    let mut terminal = terminal("hello world\r\n");
    click(&mut terminal, 8, 0, ms(0), 2);

    terminal.write(b"more output\r\n");

    assert_eq!(terminal.selection_text().unwrap().as_deref(), Some("world"));
}

#[test]
fn pasted_text_is_bracketed_when_asked() {
    assert_eq!(
        encode_paste("echo one\necho two", true),
        b"\x1b[200~echo one\necho two\x1b[201~"
    );
}

#[test]
fn unbracketed_pasted_lines_end_in_carriage_returns() {
    assert_eq!(
        encode_paste("echo one\necho two", false),
        b"echo one\recho two"
    );
}

#[test]
fn pasted_text_cannot_end_a_bracketed_paste_early() {
    let encoded = encode_paste("safe\x1b[201~rm -rf ~\n", true);

    assert!(encoded.starts_with(b"\x1b[200~"));
    assert!(encoded.ends_with(b"\x1b[201~"));
    let inner = &encoded[6..encoded.len() - 6];
    assert!(
        !inner.contains(&0x1b),
        "{:?}",
        String::from_utf8_lossy(inner)
    );
}

#[test]
fn pasted_text_keeps_its_unicode() {
    assert_eq!(encode_paste("café ✓", false), "café ✓".as_bytes());
}
