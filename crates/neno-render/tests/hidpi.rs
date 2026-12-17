//! At every scale factor, fractional ones included, cells are whole
//! pixels, so the grid stays aligned and lines stay sharp: box-drawing
//! lines run unbroken across cells in solid colour, with no blurred edge.

use neno_render::{FontSettings, Fonts, TerminalRenderer, UiState};
use neno_vt::{DefaultColors, RenderState, Rgb, Terminal};

const BG: Rgb = Rgb::new(0, 0, 0);
const FG: Rgb = Rgb::new(255, 255, 255);

#[test]
fn box_lines_join_across_cells_and_stay_sharp_at_every_scale() {
    let mut thickness = Vec::new();
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0] {
        let mut renderer =
            TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), scale).unwrap();
        let cell = renderer.cell_size();
        let pad = renderer.padding();
        let mut terminal = Terminal::new(5, 3).unwrap();
        terminal
            .set_default_colors(&DefaultColors {
                foreground: FG,
                background: BG,
                cursor: None,
                palette: None,
            })
            .unwrap();
        // A cross three cells wide and three tall.
        terminal.write("\x1b[?25l │\r\n─┼─\r\n │".as_bytes());
        let mut state = RenderState::new().unwrap();
        state.update(&mut terminal).unwrap();
        let ui = UiState::new(pad * 2 + cell.width * 5, pad * 2 + cell.height * 3);
        renderer.render(&ui, &mut state);
        let frame = renderer.frame();
        let px = |x: u32, y: u32| frame.pixel(x, y) & 0x00ff_ffff;

        // Every pixel is either background or foreground: nothing blurred.
        let mut line_rows = Vec::new();
        for y in pad + cell.height..pad + cell.height * 2 {
            let row: Vec<u32> = (pad..pad + cell.width * 3).map(|x| px(x, y)).collect();
            assert!(
                row.iter().all(|&p| p == 0 || p == 0xffffff),
                "scale {scale}: blurred"
            );
            if row.iter().all(|&p| p == 0xffffff) {
                line_rows.push(y);
            }
        }
        // The horizontal line runs unbroken across all three cells.
        assert!(
            !line_rows.is_empty(),
            "scale {scale}: horizontal line broken"
        );
        let mut line_cols = Vec::new();
        for x in pad..pad + cell.width * 3 {
            if (pad..pad + cell.height * 3).all(|y| px(x, y) == 0xffffff) {
                line_cols.push(x);
            }
        }
        assert!(!line_cols.is_empty(), "scale {scale}: vertical line broken");
        // Horizontal and vertical lines are equally thick.
        assert_eq!(line_rows.len(), line_cols.len(), "scale {scale}");
        thickness.push(line_rows.len());
    }
    // Lines get thicker (never thinner) as the scale grows.
    assert!(thickness.is_sorted(), "{thickness:?}");
    assert!(
        thickness[thickness.len() - 1] > thickness[0],
        "{thickness:?}"
    );
}
