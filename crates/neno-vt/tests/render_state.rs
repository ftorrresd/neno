//! A render state is a copy of a terminal's screen that a renderer reads:
//! the cells of each row with their text, width and style, the cursor and
//! the colours, plus which rows changed since the last frame.

use neno_vt::{
    Cell, CellWidth, CursorStyle, DefaultColors, Dirty, RenderState, Rgb, StyleColor, Terminal,
    Underline,
};

/// Updates `state` from `terminal` and returns every row's cells.
fn all_rows(state: &mut RenderState, terminal: &mut Terminal) -> Vec<Vec<Cell>> {
    state.update(terminal).expect("update");
    let mut rows = state.rows().expect("rows");
    let mut out = Vec::new();
    while rows.next().is_some() {
        let mut cells = Vec::new();
        rows.cells(&mut cells).expect("cells");
        out.push(cells);
    }
    out
}

fn text_of(cells: &[Cell]) -> String {
    cells
        .iter()
        .map(|cell| {
            if cell.text.is_empty() {
                " "
            } else {
                &cell.text
            }
        })
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[test]
fn a_render_state_holds_every_row_of_the_screen() {
    let mut terminal = Terminal::new(10, 3).unwrap();
    let mut state = RenderState::new().unwrap();

    terminal.write(b"hello\r\nworld");
    let rows = all_rows(&mut state, &mut terminal);

    assert_eq!(state.size(), (10, 3));
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.len() == 10));
    assert_eq!(text_of(&rows[0]), "hello");
    assert_eq!(text_of(&rows[1]), "world");
    assert_eq!(text_of(&rows[2]), "");
}

#[test]
fn the_cursor_reports_its_position_and_shape() {
    let mut terminal = Terminal::new(10, 3).unwrap();
    let mut state = RenderState::new().unwrap();

    terminal.write(b"ab\r\ncd");
    state.update(&mut terminal).unwrap();
    let cursor = state.cursor();
    assert_eq!(cursor.position.map(|p| (p.x, p.y)), Some((2, 1)));
    assert!(cursor.visible);
    assert_eq!(cursor.style, CursorStyle::Block);

    // DECSCUSR 6: steady bar; 4: steady underline; 1: blinking block.
    terminal.write(b"\x1b[6 q");
    state.update(&mut terminal).unwrap();
    assert_eq!(state.cursor().style, CursorStyle::Bar);
    assert!(!state.cursor().blinking);

    terminal.write(b"\x1b[4 q");
    state.update(&mut terminal).unwrap();
    assert_eq!(state.cursor().style, CursorStyle::Underline);

    terminal.write(b"\x1b[1 q");
    state.update(&mut terminal).unwrap();
    assert_eq!(state.cursor().style, CursorStyle::Block);
    assert!(state.cursor().blinking);

    // DECTCEM off hides the cursor.
    terminal.write(b"\x1b[?25l");
    state.update(&mut terminal).unwrap();
    assert!(!state.cursor().visible);
}

#[test]
fn cells_carry_their_style_and_resolved_colours() {
    let mut terminal = Terminal::new(20, 2).unwrap();
    let mut state = RenderState::new().unwrap();

    // Bold italic, true-colour foreground, palette background 4, curly
    // underline in palette colour 1, then strikethrough + inverse.
    terminal.write(b"\x1b[1;3;38;2;255;128;0;48;5;4;4:3;58;5;1mA\x1b[0;9;7mB\x1b[0mC");
    let rows = all_rows(&mut state, &mut terminal);
    let palette = state.colors().palette;

    let a = &rows[0][0];
    assert_eq!(a.text, "A");
    assert!(a.style.bold && a.style.italic);
    assert_eq!(a.style.underline, Underline::Curly);
    assert_eq!(a.style.underline_color, StyleColor::Palette(1));
    assert_eq!(a.fg, Some(Rgb::new(255, 128, 0)));
    assert_eq!(a.bg, Some(palette[4]));

    let b = &rows[0][1];
    assert!(b.style.strikethrough && b.style.inverse);
    assert!(!b.style.bold);
    assert_eq!(b.fg, None);
    assert_eq!(b.bg, None);

    let c = &rows[0][2];
    assert_eq!(c.style, Default::default());
}

#[test]
fn every_underline_style_is_reported() {
    let mut terminal = Terminal::new(10, 1).unwrap();
    let mut state = RenderState::new().unwrap();

    terminal.write(b"\x1b[4:1mS\x1b[4:2mD\x1b[4:3mC\x1b[4:4mO\x1b[4:5mH\x1b[24mN");
    let rows = all_rows(&mut state, &mut terminal);
    let underlines: Vec<Underline> = rows[0][..6].iter().map(|c| c.style.underline).collect();

    assert_eq!(
        underlines,
        [
            Underline::Single,
            Underline::Double,
            Underline::Curly,
            Underline::Dotted,
            Underline::Dashed,
            Underline::None,
        ]
    );
}

#[test]
fn wide_characters_take_two_cells_and_combining_marks_stay_in_one() {
    let mut terminal = Terminal::new(10, 1).unwrap();
    let mut state = RenderState::new().unwrap();

    terminal.write("中e\u{301}x".as_bytes());
    let rows = all_rows(&mut state, &mut terminal);
    let row = &rows[0];

    assert_eq!(row[0].text, "中");
    assert_eq!(row[0].width, CellWidth::Wide);
    assert_eq!(row[1].width, CellWidth::SpacerTail);
    assert_eq!(row[2].text, "e\u{301}");
    assert_eq!(row[2].width, CellWidth::Narrow);
    assert_eq!(row[3].text, "x");
}

#[test]
fn only_changed_rows_are_dirty_after_a_frame_is_drawn() {
    let mut terminal = Terminal::new(10, 4).unwrap();
    let mut state = RenderState::new().unwrap();

    terminal.write(b"one\r\ntwo\r\nthree");
    state.update(&mut terminal).unwrap();
    assert_eq!(state.dirty(), Dirty::Full);
    state.clean();

    // Nothing changed: the frame is clean.
    state.update(&mut terminal).unwrap();
    assert_eq!(state.dirty(), Dirty::Clean);
    assert_eq!(state.rows().unwrap().next_dirty(), None);

    // Rewrite row 1 only. (The cursor leaves row 2, which makes that row
    // dirty too, so the renderer can erase the old cursor.)
    terminal.write(b"\x1b[2;1HTWO");
    state.update(&mut terminal).unwrap();
    assert_eq!(state.dirty(), Dirty::Partial);
    let mut rows = state.rows().unwrap();
    let mut dirty = Vec::new();
    while let Some(y) = rows.next_dirty() {
        let mut cells = Vec::new();
        rows.cells(&mut cells).unwrap();
        dirty.push((y, text_of(&cells)));
    }
    assert!(dirty.contains(&(1, "TWO".to_owned())));
    assert!(dirty.iter().all(|(y, _)| *y == 1 || *y == 2), "{dirty:?}");
}

#[test]
fn default_colours_set_on_the_terminal_reach_the_render_state() {
    let mut terminal = Terminal::new(10, 2).unwrap();
    let mut state = RenderState::new().unwrap();
    let mut palette = [Rgb::new(0, 0, 0); 256];
    palette[1] = Rgb::new(0xf7, 0x76, 0x8e);
    terminal
        .set_default_colors(&DefaultColors {
            foreground: Rgb::new(0xc0, 0xca, 0xf5),
            background: Rgb::new(0x1a, 0x1b, 0x26),
            cursor: Some(Rgb::new(0xff, 0x00, 0xff)),
            palette: Some(palette),
        })
        .unwrap();

    terminal.write(b"x");
    state.update(&mut terminal).unwrap();
    let colors = state.colors();
    assert_eq!(colors.foreground, Rgb::new(0xc0, 0xca, 0xf5));
    assert_eq!(colors.background, Rgb::new(0x1a, 0x1b, 0x26));
    assert_eq!(colors.cursor, Some(Rgb::new(0xff, 0x00, 0xff)));
    assert_eq!(colors.palette[1], Rgb::new(0xf7, 0x76, 0x8e));

    // DECSCNM (reverse video for the whole screen) swaps them.
    terminal.write(b"\x1b[?5h");
    state.update(&mut terminal).unwrap();
    assert_eq!(state.colors().foreground, Rgb::new(0x1a, 0x1b, 0x26));
    assert_eq!(state.colors().background, Rgb::new(0xc0, 0xca, 0xf5));
}

#[test]
fn resizing_the_terminal_resizes_the_render_state() {
    let mut terminal = Terminal::new(10, 2).unwrap();
    let mut state = RenderState::new().unwrap();

    terminal.resize_with_cell_size(30, 5, 8, 16).unwrap();
    state.update(&mut terminal).unwrap();

    assert_eq!(state.size(), (30, 5));
    assert_eq!(state.dirty(), Dirty::Full);
}
