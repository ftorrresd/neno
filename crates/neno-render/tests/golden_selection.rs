//! Golden images of selected text (spec, Seam 2; ticket 24): a terminal is
//! fed bytes, text is selected with the pointer gestures a window uses, and
//! the frame must match the PNG under `tests/golden/`. Selected cells swap
//! their text and background colours, also in colour and inverse text.
//! `cargo xtask golden --update` rewrites the images.

use std::path::Path;
use std::time::Duration;

use neno_render::{FontSettings, Fonts, TerminalRenderer, UiState, golden};
use neno_vt::{
    ClickSettings, DefaultColors, PointerAt, RenderState, Rgb, SelectionLayout, Terminal,
};

const BG: Rgb = Rgb::new(0x1a, 0x1b, 0x26);
const FG: Rgb = Rgb::new(0xc0, 0xca, 0xf5);
const CURSOR: Rgb = Rgb::new(0xff, 0x9e, 0x64);

const TEXT: &[u8] = b"\x1b[?25lplain words here\r\n\
    \x1b[31mred\x1b[0m \x1b[42mgreen bg\x1b[0m \x1b[7minverse\x1b[0m\r\n\
    wide \xe4\xb8\xad\xe6\x96\x87 and \xe2\x94\x80\xe2\x94\x80 box\r\n\
    last line";

struct Selecting {
    terminal: Terminal,
    renderer: TerminalRenderer,
}

impl Selecting {
    fn new() -> Selecting {
        let renderer =
            TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
        let mut terminal = Terminal::new(24, 4).unwrap();
        terminal
            .set_default_colors(&DefaultColors {
                foreground: FG,
                background: BG,
                cursor: Some(CURSOR),
                palette: None,
            })
            .unwrap();
        terminal.write(TEXT);
        Selecting { terminal, renderer }
    }

    /// The pointer over the right half of cell (`col`, `row`), as the
    /// window computes it from the renderer's metrics.
    fn at(&self, col: u16, row: u16) -> PointerAt {
        let cell = self.renderer.cell_size();
        let pad = self.renderer.padding();
        PointerAt {
            col,
            row,
            x: f64::from(pad + u32::from(col) * cell.width + cell.width * 3 / 4),
            y: f64::from(pad + u32::from(row) * cell.height + cell.height / 2),
        }
    }

    fn left_of(&self, col: u16, row: u16) -> PointerAt {
        let cell = self.renderer.cell_size();
        PointerAt {
            x: self.at(col, row).x - f64::from(cell.width / 2),
            ..self.at(col, row)
        }
    }

    fn layout(&self) -> SelectionLayout {
        let cell = self.renderer.cell_size();
        let pad = self.renderer.padding();
        SelectionLayout {
            columns: 24,
            cell_width: cell.width,
            padding_left: pad,
            height: pad * 2 + cell.height * 4,
        }
    }

    fn check(mut self, name: &str) {
        let cell = self.renderer.cell_size();
        let pad = self.renderer.padding();
        let mut state = RenderState::new().unwrap();
        state.update(&mut self.terminal).unwrap();
        let ui = UiState::new(pad * 2 + cell.width * 24, pad * 2 + cell.height * 4);
        self.renderer.render(&ui, &mut state);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
        if let Err(e) = golden::check(&dir, name, self.renderer.frame()) {
            panic!("{e}");
        }
    }
}

fn clicks() -> ClickSettings {
    ClickSettings {
        repeat_interval: Duration::from_millis(500),
        repeat_distance: 10.0,
    }
}

#[test]
fn a_selection_across_styled_rows() {
    let mut scene = Selecting::new();
    let (from, to) = (scene.left_of(6, 0), scene.at(9, 2));
    scene
        .terminal
        .select_press(from, Duration::ZERO, &clicks())
        .unwrap();
    let layout = scene.layout();
    scene.terminal.select_drag(to, &layout, false).unwrap();
    scene.terminal.select_release(Some((9, 2)));
    scene.check("selection_rows");
}

#[test]
fn a_double_clicked_word() {
    let mut scene = Selecting::new();
    let at = scene.at(6, 1);
    for n in 0..2 {
        scene
            .terminal
            .select_press(at, Duration::from_millis(100 * n), &clicks())
            .unwrap();
        scene.terminal.select_release(Some((6, 1)));
    }
    assert_eq!(
        scene.terminal.selection_text().unwrap().as_deref(),
        Some("green")
    );
    scene.check("selection_word");
}

#[test]
fn a_rectangle() {
    let mut scene = Selecting::new();
    let (from, to) = (scene.left_of(2, 0), scene.at(8, 3));
    scene
        .terminal
        .select_press(from, Duration::ZERO, &clicks())
        .unwrap();
    let layout = scene.layout();
    scene.terminal.select_drag(to, &layout, true).unwrap();
    scene.check("selection_rectangle");
}
