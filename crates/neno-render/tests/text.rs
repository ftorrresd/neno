//! A frame shows the terminal's text in its cells, in the terminal's
//! colours, on a grid of whole-pixel cells.

use neno_render::{FontSettings, Fonts, TerminalRenderer, UiState};
use neno_vt::{DefaultColors, RenderState, Rgb, Terminal};

const BG: Rgb = Rgb::new(0x10, 0x20, 0x30);
const FG: Rgb = Rgb::new(0xf0, 0xe0, 0xd0);

fn rgb(px: u32) -> Rgb {
    Rgb::new((px >> 16) as u8, (px >> 8) as u8, px as u8)
}

fn terminal(cols: u16, rows: u16) -> Terminal {
    let mut terminal = Terminal::new(cols, rows).unwrap();
    terminal
        .set_default_colors(&DefaultColors {
            foreground: FG,
            background: BG,
            cursor: None,
            palette: None,
        })
        .unwrap();
    terminal
}

#[test]
fn text_is_drawn_in_its_cells_and_the_rest_is_background() {
    let mut renderer =
        TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
    let cell = renderer.cell_size();
    let pad = renderer.padding();
    let mut terminal = terminal(10, 2);
    terminal.write(b"\x1b[?25lH");
    let mut state = RenderState::new().unwrap();
    state.update(&mut terminal).unwrap();

    let (w, h) = (pad * 2 + cell.width * 10, pad * 2 + cell.height * 2);
    renderer.render(&UiState::new(w, h), &mut state);
    let frame = renderer.frame();

    assert_eq!((frame.width(), frame.height()), (w, h));
    let in_cell = |col: u32, row: u32| {
        let mut pixels = Vec::new();
        for y in pad + row * cell.height..pad + (row + 1) * cell.height {
            for x in pad + col * cell.width..pad + (col + 1) * cell.width {
                pixels.push(rgb(frame.pixel(x, y)));
            }
        }
        pixels
    };
    // "H" puts foreground-coloured pixels in cell (0, 0)...
    assert!(in_cell(0, 0).contains(&FG));
    // ...and every other cell, and the padding, is plain background.
    for (col, row) in [(1, 0), (5, 0), (0, 1), (9, 1)] {
        assert!(
            in_cell(col, row).iter().all(|&p| p == BG),
            "cell {col},{row}"
        );
    }
    assert_eq!(rgb(frame.pixel(0, 0)), BG);
    assert_eq!(rgb(frame.pixel(w - 1, h - 1)), BG);
}

#[test]
fn cells_are_whole_pixels_and_scale_with_the_display() {
    let font = FontSettings::default();
    let at_1 = TerminalRenderer::new(Fonts::embedded(), &font, 1.0)
        .unwrap()
        .cell_size();
    let at_2 = TerminalRenderer::new(Fonts::embedded(), &font, 2.0)
        .unwrap()
        .cell_size();
    let at_1_25 = TerminalRenderer::new(Fonts::embedded(), &font, 1.25)
        .unwrap()
        .cell_size();

    assert!(at_1.width >= 6 && at_1.height > at_1.width);
    // Twice the scale gives (within rounding) twice the cell.
    assert!(
        at_2.width.abs_diff(at_1.width * 2) <= 1,
        "{at_1:?} {at_2:?}"
    );
    assert!(
        at_2.height.abs_diff(at_1.height * 2) <= 1,
        "{at_1:?} {at_2:?}"
    );
    assert!(at_1_25.width > at_1.width && at_1_25.width < at_2.width);
}

#[test]
fn the_grid_size_is_what_fits_in_the_surface() {
    let renderer = TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
    let cell = renderer.cell_size();
    let pad = renderer.padding();

    let grid = renderer.grid_size(
        pad * 2 + cell.width * 80 + cell.width / 2,
        pad * 2 + cell.height * 24,
    );
    assert_eq!((grid.cols, grid.rows), (80, 24));

    // A tiny surface still gets one cell.
    let grid = renderer.grid_size(1, 1);
    assert_eq!((grid.cols, grid.rows), (1, 1));
}
