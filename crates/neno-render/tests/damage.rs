//! Only the rows that changed are redrawn, and the damage says which
//! pixels changed; a frame drawn row by row matches one drawn in full.

use neno_render::{FontSettings, Fonts, Rect, TerminalRenderer, UiState};
use neno_vt::{RenderState, Terminal};

struct Setup {
    renderer: TerminalRenderer,
    terminal: Terminal,
    state: RenderState,
    ui: UiState,
}

fn setup(cols: u16, rows: u16) -> Setup {
    let renderer = TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
    let cell = renderer.cell_size();
    let pad = renderer.padding();
    let ui = UiState::new(
        pad * 2 + cell.width * u32::from(cols),
        pad * 2 + cell.height * u32::from(rows),
    );
    Setup {
        renderer,
        terminal: Terminal::new(cols, rows).unwrap(),
        state: RenderState::new().unwrap(),
        ui,
    }
}

impl Setup {
    fn feed(&mut self, bytes: &[u8]) -> neno_render::Damage {
        self.terminal.write(bytes);
        self.state.update(&mut self.terminal).unwrap();
        self.renderer.render(&self.ui, &mut self.state)
    }

    fn row_rect(&self, row: u32) -> Rect {
        let cell = self.renderer.cell_size();
        let pad = self.renderer.padding();
        Rect::new(0, pad + row * cell.height, self.ui.width, cell.height)
    }
}

#[test]
fn the_first_frame_is_drawn_in_full() {
    let mut s = setup(20, 5);
    let damage = s.feed(b"hello");
    assert!(damage.is_full());
    assert_eq!(damage.rects(), [Rect::new(0, 0, s.ui.width, s.ui.height)]);
}

#[test]
fn nothing_changed_means_nothing_to_present() {
    let mut s = setup(20, 5);
    s.feed(b"hello");
    let damage = s.feed(b"");
    assert!(damage.is_empty(), "{damage:?}");
}

#[test]
fn writing_to_one_row_damages_only_that_row() {
    let mut s = setup(20, 5);
    // Hide the cursor so only the written row changes.
    s.feed(b"\x1b[?25lone\r\ntwo\r\nthree");
    let damage = s.feed(b"\x1b[4;1Hfour");
    assert!(!damage.is_full());
    let row = s.row_rect(3);
    assert!(
        damage
            .rects()
            .iter()
            .any(|d| d.y <= row.y && d.y + d.height >= row.y + row.height),
        "{damage:?}"
    );
    // libghostty-vt also marks the row the cursor left (row 2) dirty, even
    // with the cursor hidden; the rows around stay untouched.
    for row in [0, 1, 4] {
        let r = s.row_rect(row);
        assert!(
            damage
                .rects()
                .iter()
                .all(|d| d.y + d.height <= r.y || d.y >= r.y + r.height),
            "row {row} damaged: {damage:?}"
        );
    }
}

#[test]
fn moving_the_cursor_redraws_the_rows_it_left_and_entered() {
    let mut s = setup(20, 5);
    s.feed(b"one\r\ntwo");
    let damage = s.feed(b"\x1b[5;3H");
    let covered = |row| {
        let r = s.row_rect(row);
        damage
            .rects()
            .iter()
            .any(|d| d.y <= r.y && d.y + d.height >= r.y + r.height)
    };
    assert!(covered(1) && covered(4), "{damage:?}");
}

#[test]
fn a_frame_drawn_row_by_row_matches_one_drawn_in_full() {
    let mut s = setup(30, 6);
    s.feed(b"\x1b[1;31mred\x1b[0m line\r\n\x1b[44mblue bg\x1b[0m\r\n");
    s.feed(b"\x1b[2;1H\x1b[4mreplaced\x1b[0m\x1b[6;10Hend");
    s.feed(b"\x1b[3;5H\xe4\xb8\xad\xe6\x96\x87"); // 中文
    let incremental = s.renderer.frame().clone();

    let mut fresh = setup(30, 6);
    fresh.terminal = s.terminal;
    fresh.state.update(&mut fresh.terminal).unwrap();
    fresh.renderer.render(&fresh.ui, &mut fresh.state);
    assert!(
        fresh.renderer.frame() == &incremental,
        "incremental and full frames differ"
    );
}

#[test]
fn a_resize_redraws_everything() {
    let mut s = setup(20, 5);
    s.feed(b"hello");
    s.ui.width += 10;
    let damage = s.feed(b"");
    assert!(damage.is_full());
    assert_eq!(s.renderer.frame().width(), s.ui.width);
}

#[test]
fn losing_focus_redraws_the_cursor_row_as_an_outline() {
    let mut s = setup(20, 5);
    s.feed(b"\x1b[3;4H");
    s.ui.focused = false;
    let damage = s.feed(b"");
    assert_eq!(damage.rects(), [s.row_rect(2)]);
}

/// A window's frame is put together from the terminal's frame and the
/// widgets above it, so its damage is too.
#[test]
fn damage_can_be_put_together_from_the_parts_of_a_window() {
    let damage = neno_render::Damage::of([
        Rect::new(0, 40, 100, 10),
        Rect::new(0, 0, 100, 38),
        Rect::new(0, 50, 100, 10),
        Rect::new(0, 90, 0, 5),
        Rect::new(0, 55, 100, 10),
    ]);
    assert_eq!(
        damage.rects(),
        &[Rect::new(0, 0, 100, 38), Rect::new(0, 40, 100, 25)]
    );
    assert!(!damage.is_full());
    assert!(neno_render::Damage::of([]).is_empty());

    let full = neno_render::Damage::full(100, 60);
    assert!(full.is_full());
    assert_eq!(full.rects(), &[Rect::new(0, 0, 100, 60)]);
    assert!(neno_render::Damage::full(0, 60).is_empty());
}
