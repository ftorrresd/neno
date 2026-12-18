//! Bold brightening (`bold-is-bright` in the config file): off by default,
//! so bold text keeps its colour; on, bold text in colours 0–7 is drawn in
//! colours 8–15. libghostty-vt leaves this to the renderer.

use neno_render::{CellSize, FontSettings, Fonts, Frame, TerminalRenderer, UiState};
use neno_vt::{DefaultColors, RenderState, Rgb, Terminal};

const BG: Rgb = Rgb::new(0x10, 0x20, 0x30);
const FG: Rgb = Rgb::new(0xf0, 0xe0, 0xd0);
/// Colour 1 (red) and colour 9 (bright red) of the test palette.
const RED: Rgb = Rgb::new(0xcd, 0x00, 0x00);
const BRIGHT_RED: Rgb = Rgb::new(0xff, 0x00, 0x00);

/// A palette with red and bright red, the rest grey.
fn palette() -> [Rgb; 256] {
    let mut palette = [Rgb::new(0x80, 0x80, 0x80); 256];
    palette[1] = RED;
    palette[9] = BRIGHT_RED;
    palette
}

/// The cells of the test line, by column: bold red (SGR 31), bold red as a
/// 256-colour index, plain red, bold bright red, bold direct colour.
const LINE: &[u8] = b"\x1b[?25l\x1b[1;31mR\x1b[0m \x1b[1;38;5;1mR\x1b[0m \x1b[31mR\x1b[0m \
                      \x1b[1;91mR\x1b[0m \x1b[1;38;2;205;0;0mR\x1b[0m";

struct Scene {
    renderer: TerminalRenderer,
    terminal: Terminal,
    state: RenderState,
    ui: UiState,
}

impl Scene {
    fn new(bytes: &[u8]) -> Scene {
        let renderer =
            TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
        let mut terminal = Terminal::new(12, 1).unwrap();
        terminal
            .set_default_colors(&DefaultColors {
                foreground: FG,
                background: BG,
                cursor: None,
                palette: Some(palette()),
            })
            .unwrap();
        terminal.write(bytes);
        let cell = renderer.cell_size();
        let pad = renderer.padding();
        let ui = UiState::new(pad * 2 + cell.width * 12, pad * 2 + cell.height);
        Scene {
            renderer,
            terminal,
            state: RenderState::new().unwrap(),
            ui,
        }
    }

    fn render(&mut self) -> Frame {
        self.state.update(&mut self.terminal).unwrap();
        self.renderer.render(&self.ui, &mut self.state);
        self.renderer.frame().clone()
    }

    /// The colours in column `col` of `frame`.
    fn cell(&self, frame: &Frame, col: u32) -> Vec<Rgb> {
        let CellSize { width, height } = self.renderer.cell_size();
        let pad = self.renderer.padding();
        let mut pixels = Vec::new();
        for y in pad..pad + height {
            for x in pad + col * width..pad + (col + 1) * width {
                let px = frame.pixel(x, y);
                pixels.push(Rgb::new((px >> 16) as u8, (px >> 8) as u8, px as u8));
            }
        }
        pixels
    }
}

#[test]
fn bold_text_keeps_its_colour_by_default() {
    let mut scene = Scene::new(LINE);
    let frame = scene.render();

    assert!(!scene.renderer.bold_is_bright());
    for col in [0, 2, 4, 8] {
        let cell = scene.cell(&frame, col);
        assert!(cell.contains(&RED), "column {col} is red");
        assert!(!cell.contains(&BRIGHT_RED), "column {col} isn't bright");
    }
    assert!(scene.cell(&frame, 6).contains(&BRIGHT_RED));
}

#[test]
fn bold_is_bright_draws_bold_text_in_colours_0_to_7_in_colours_8_to_15() {
    let mut scene = Scene::new(LINE);
    scene.renderer.set_bold_is_bright(true);
    let frame = scene.render();

    for col in [0, 2] {
        let cell = scene.cell(&frame, col);
        assert!(cell.contains(&BRIGHT_RED), "column {col} is bright red");
        assert!(!cell.contains(&RED), "column {col} isn't plain red");
    }
    // Not bold, already bright, or a direct colour: unchanged.
    assert!(scene.cell(&frame, 4).contains(&RED));
    assert!(scene.cell(&frame, 6).contains(&BRIGHT_RED));
    assert!(scene.cell(&frame, 8).contains(&RED));
}

#[test]
fn turning_it_on_redraws_the_whole_frame() {
    let mut scene = Scene::new(LINE);
    scene.render();

    scene.renderer.set_bold_is_bright(true);
    scene.state.update(&mut scene.terminal).unwrap();
    let damage = scene.renderer.render(&scene.ui, &mut scene.state);

    assert!(damage.is_full());
    let frame = scene.renderer.frame().clone();
    assert!(scene.cell(&frame, 0).contains(&BRIGHT_RED));
}

#[test]
fn the_bright_colour_a_program_set_is_the_one_drawn() {
    // OSC 4 sets colour 9 to green.
    let mut scene = Scene::new(&[b"\x1b]4;9;#00ff00\x07", LINE].concat());
    scene.renderer.set_bold_is_bright(true);
    let frame = scene.render();

    assert!(scene.cell(&frame, 0).contains(&Rgb::new(0, 0xff, 0)));
}
