//! Scrolling the viewport back through the scrollback (the mouse wheel
//! when the program doesn't track the mouse) and down to the live screen.

use neno_vt::{RenderState, Terminal};

/// The text of the viewport's first row.
fn top_row(terminal: &mut Terminal) -> String {
    let mut state = RenderState::new().unwrap();
    state.update(terminal).unwrap();
    let mut rows = state.rows().unwrap();
    rows.next().unwrap();
    let mut cells = Vec::new();
    rows.cells(&mut cells).unwrap();
    cells.iter().map(|c| c.text.as_str()).collect::<String>()
}

fn twenty_lines() -> Terminal {
    let mut terminal = Terminal::new(10, 5).unwrap();
    let lines: Vec<String> = (1..=20).map(|n| n.to_string()).collect();
    terminal.write(lines.join("\r\n").as_bytes());
    terminal
}

#[test]
fn the_viewport_scrolls_back_and_down_again() {
    let mut terminal = twenty_lines();
    assert!(terminal.viewport_at_bottom());
    assert_eq!(top_row(&mut terminal), "16");

    terminal.scroll_viewport(-3);
    assert!(!terminal.viewport_at_bottom());
    assert_eq!(top_row(&mut terminal), "13");

    terminal.scroll_viewport(1);
    assert_eq!(top_row(&mut terminal), "14");

    // Not past the top of the scrollback, nor below the live screen.
    terminal.scroll_viewport(-100);
    assert_eq!(top_row(&mut terminal), "1");
    terminal.scroll_viewport(100);
    assert!(terminal.viewport_at_bottom());

    terminal.scroll_viewport(-5);
    terminal.scroll_viewport_to_bottom();
    assert!(terminal.viewport_at_bottom());
    assert_eq!(top_row(&mut terminal), "16");
}

#[test]
fn the_alternate_screen_has_nothing_to_scroll_back_to() {
    let mut terminal = twenty_lines();
    terminal.write(b"\x1b[?1049h\x1b[Hfull");
    terminal.scroll_viewport(-3);
    assert!(terminal.viewport_at_bottom());
    assert_eq!(top_row(&mut terminal), "full");
}
