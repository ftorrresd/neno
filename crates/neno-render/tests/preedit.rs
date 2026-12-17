//! An input method's composing text (preedit) is drawn at the cursor,
//! underlined, over the terminal's cells, and goes away when composing
//! ends. The oracle is the terminal itself: composing "abc" at the cursor
//! must look exactly like a program writing underlined "abc" there.

use neno_render::{Damage, FontSettings, Fonts, Frame, Preedit, TerminalRenderer, UiState};
use neno_vt::{DefaultColors, RenderState, Rgb, Terminal};

const COLS: u16 = 20;
const ROWS: u16 = 4;

struct Screen {
    renderer: TerminalRenderer,
    terminal: Terminal,
    state: RenderState,
    ui: UiState,
}

impl Screen {
    /// A terminal fed `bytes`, drawn once.
    fn new(bytes: &[u8]) -> Screen {
        let renderer =
            TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
        let cell = renderer.cell_size();
        let pad = renderer.padding();
        let mut terminal = Terminal::new(COLS, ROWS).unwrap();
        terminal
            .set_default_colors(&DefaultColors {
                foreground: Rgb::new(0xc0, 0xca, 0xf5),
                background: Rgb::new(0x1a, 0x1b, 0x26),
                cursor: Some(Rgb::new(0xff, 0x9e, 0x64)),
                palette: None,
            })
            .unwrap();
        terminal.write(bytes);
        let ui = UiState::new(
            pad * 2 + cell.width * u32::from(COLS),
            pad * 2 + cell.height * u32::from(ROWS),
        );
        let mut screen = Screen {
            renderer,
            terminal,
            state: RenderState::new().unwrap(),
            ui,
        };
        screen.render();
        screen
    }

    fn render(&mut self) -> Damage {
        self.state.update(&mut self.terminal).unwrap();
        self.renderer.render(&self.ui, &mut self.state)
    }

    fn frame(&self) -> Frame {
        self.renderer.frame().clone()
    }

    /// The pixel rows of grid row `row`.
    fn row_band(&self, row: u32) -> (u32, u32) {
        let top = self.renderer.padding() + row * self.renderer.cell_size().height;
        (top, top + self.renderer.cell_size().height)
    }
}

fn assert_same(actual: &Frame, expected: &Frame, what: &str) {
    assert_eq!(actual.width(), expected.width());
    let differing = actual
        .pixels()
        .iter()
        .zip(expected.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(differing, 0, "{what}: {differing} pixels differ");
}

/// A prompt with the cursor after it, at row 1, column 2.
const PROMPT: &[u8] = b"\r\n$ ";

#[test]
fn composing_text_is_drawn_underlined_at_the_cursor() {
    let mut screen = Screen::new(PROMPT);
    screen.renderer.set_preedit(Some(Preedit::new("abc", None)));
    let damage = screen.render();
    // A program writing underlined "abc" there, with its cursor hidden.
    let oracle = Screen::new(b"\r\n$ \x1b[4mabc\x1b[?25l");
    assert_same(&screen.frame(), &oracle.frame(), "preedit");
    // Only the cursor's row was drawn again.
    let (top, bottom) = screen.row_band(1);
    assert!(!damage.is_empty());
    for rect in damage.rects() {
        assert!(rect.y >= top && rect.y + rect.height <= bottom, "{rect:?}");
    }
}

#[test]
fn the_composing_caret_is_a_bar() {
    let mut screen = Screen::new(PROMPT);
    // The caret after "a" (byte 1).
    screen
        .renderer
        .set_preedit(Some(Preedit::new("abc", Some((1, 1)))));
    screen.render();
    // A bar cursor at column 3 (1-based 4).
    let oracle = Screen::new(b"\r\n$ \x1b[4mabc\x1b[0m\x1b[2;4H\x1b[6 q");
    assert_same(&screen.frame(), &oracle.frame(), "caret");
}

#[test]
fn the_part_being_converted_is_highlighted() {
    let mut screen = Screen::new(PROMPT);
    screen
        .renderer
        .set_preedit(Some(Preedit::new("abcd", Some((1, 3)))));
    screen.render();
    let oracle = Screen::new(b"\r\n$ \x1b[4ma\x1b[7mbc\x1b[27md\x1b[?25l");
    assert_same(&screen.frame(), &oracle.frame(), "conversion");
}

#[test]
fn composing_ends_and_the_screen_comes_back() {
    let mut screen = Screen::new(PROMPT);
    let before = screen.frame();
    screen.renderer.set_preedit(Some(Preedit::new("xyz", None)));
    screen.render();
    screen.renderer.set_preedit(None);
    let damage = screen.render();
    assert!(!damage.is_empty());
    assert_same(&screen.frame(), &before, "after composing");
    // An empty preedit is no preedit.
    screen.renderer.set_preedit(Some(Preedit::new("", None)));
    screen.render();
    assert_same(&screen.frame(), &before, "empty preedit");
}

#[test]
fn wide_characters_take_two_cells_and_long_text_stays_on_the_row() {
    // "日本" is four cells wide.
    let mut screen = Screen::new(PROMPT);
    screen
        .renderer
        .set_preedit(Some(Preedit::new("日本", None)));
    screen.render();
    let oracle = Screen::new("\r\n$ \x1b[4m日本\x1b[?25l".as_bytes());
    assert_same(&screen.frame(), &oracle.frame(), "wide");

    // Near the end of the row, the composing text moves left to fit.
    let mut screen = Screen::new(b"\r\n\x1b[18G");
    screen
        .renderer
        .set_preedit(Some(Preedit::new("hello", None)));
    screen.render();
    let oracle = Screen::new(b"\r\n\x1b[16G\x1b[4mhello\x1b[?25l");
    assert_same(&screen.frame(), &oracle.frame(), "moved left");
}

#[test]
fn the_terminal_cells_under_the_composing_text_are_kept() {
    // Text right of the cursor shows again when composing ends, and
    // output arriving while composing is drawn around it.
    let mut screen = Screen::new(b"\r\n$ 0123456789\x1b[2;3H");
    let before = screen.frame();
    screen.renderer.set_preedit(Some(Preedit::new("ab", None)));
    screen.render();
    let oracle = Screen::new(b"\r\n$ \x1b[4mab\x1b[0m23456789\x1b[?25l");
    assert_same(&screen.frame(), &oracle.frame(), "over text");
    screen.renderer.set_preedit(None);
    screen.render();
    assert_same(&screen.frame(), &before, "restored");
}

#[test]
fn an_unchanged_composing_text_is_not_drawn_again() {
    let mut screen = Screen::new(PROMPT);
    screen
        .renderer
        .set_preedit(Some(Preedit::new("abc", Some((3, 3)))));
    screen.render();
    screen
        .renderer
        .set_preedit(Some(Preedit::new("abc", Some((3, 3)))));
    assert!(screen.render().is_empty());
}
