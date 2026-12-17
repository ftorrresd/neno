//! Golden images (spec, Seam 2): a local terminal is fed bytes, a frame is
//! drawn without a display server, and the frame must match the PNG under
//! `tests/golden/` pixel for pixel. `cargo xtask golden --update` rewrites
//! the PNGs after an intended change; review them like code.

use std::path::Path;

use neno_render::{FontSettings, Fonts, Frame, TerminalRenderer, UiState, golden};
use neno_vt::{DefaultColors, RenderState, Rgb, Terminal};

const BG: Rgb = Rgb::new(0x1a, 0x1b, 0x26);
const FG: Rgb = Rgb::new(0xc0, 0xca, 0xf5);
const CURSOR: Rgb = Rgb::new(0xff, 0x9e, 0x64);

struct Scene {
    cols: u16,
    rows: u16,
    scale: f64,
    font: FontSettings,
    focused: bool,
}

impl Scene {
    fn new(cols: u16, rows: u16) -> Scene {
        Scene {
            cols,
            rows,
            scale: 1.0,
            font: FontSettings::default(),
            focused: true,
        }
    }

    fn scale(mut self, scale: f64) -> Scene {
        self.scale = scale;
        self
    }

    fn font_size(mut self, size: f32) -> Scene {
        self.font.size = size;
        self
    }

    fn unfocused(mut self) -> Scene {
        self.focused = false;
        self
    }

    /// The frame for a terminal fed `bytes`.
    fn render(&self, bytes: &[u8]) -> Frame {
        let mut renderer =
            TerminalRenderer::new(Fonts::embedded(), &self.font, self.scale).unwrap();
        let cell = renderer.cell_size();
        let pad = renderer.padding();
        let mut terminal = Terminal::new(self.cols, self.rows).unwrap();
        terminal
            .set_default_colors(&DefaultColors {
                foreground: FG,
                background: BG,
                cursor: Some(CURSOR),
                palette: None,
            })
            .unwrap();
        terminal.write(bytes);
        let mut state = RenderState::new().unwrap();
        state.update(&mut terminal).unwrap();
        let ui = UiState {
            width: pad * 2 + cell.width * u32::from(self.cols),
            height: pad * 2 + cell.height * u32::from(self.rows),
            focused: self.focused,
            cursor_blink_on: true,
        };
        renderer.render(&ui, &mut state);
        renderer.frame().clone()
    }

    fn check(&self, name: &str, bytes: &[u8]) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
        let frame = self.render(bytes);
        if let Err(e) = golden::check(&dir, name, &frame) {
            panic!("{e}");
        }
    }
}

/// Hides the cursor, so scenes about text show only text.
const NO_CURSOR: &[u8] = b"\x1b[?25l";

fn with_cursor_hidden(bytes: &[u8]) -> Vec<u8> {
    [NO_CURSOR, bytes].concat()
}

#[test]
fn ansi_styles() {
    Scene::new(36, 7).check(
        "ansi_styles",
        &with_cursor_hidden(
            b"plain \x1b[1mbold\x1b[0m \x1b[2mfaint\x1b[0m \x1b[3mitalic\x1b[0m \x1b[1;3mbold-it\x1b[0m\r\n\
              \x1b[4munderline\x1b[0m \x1b[9mstrike\x1b[0m \x1b[53moverline\x1b[0m\r\n\
              \x1b[7minverse\x1b[0m [\x1b[8minvisible\x1b[0m] \x1b[5mblink\x1b[0m\r\n\
              \x1b[1;4;9;53;31mall at once\x1b[0m \x1b[2;7mfaint inv\x1b[0m\r\n\
              \x1b[1;31mbold red\x1b[0m \x1b[2;32mfaint green\x1b[0m\r\n\
              \x1b[3;4:3;58;2;255;0;0mitalic curly red line\x1b[0m",
        ),
    );
}

#[test]
fn every_underline_style() {
    Scene::new(24, 6).check(
        "underlines",
        &with_cursor_hidden(
            b"\x1b[4:1msingle underline\x1b[0m\r\n\
              \x1b[4:2mdouble underline\x1b[0m\r\n\
              \x1b[4:3mcurly underline\x1b[0m\r\n\
              \x1b[4:4mdotted underline\x1b[0m\r\n\
              \x1b[4:5mdashed underline\x1b[0m\r\n\
              \x1b[4:3;58;5;196mcoloured curly\x1b[0m",
        ),
    );
}

#[test]
fn palette_and_true_colour() {
    let mut bytes = with_cursor_hidden(b"");
    // The 16 ANSI colours as foreground and background.
    for i in 0..8 {
        bytes.extend(format!("\x1b[3{i}m{i}\x1b[9{i}m{i}").bytes());
    }
    bytes.extend(b"\x1b[0m\r\n");
    for i in 0..8 {
        bytes.extend(format!("\x1b[4{i}m \x1b[10{i}m \x1b[0m").bytes());
    }
    bytes.extend(b"\r\n");
    // A slice of the 256-colour cube and the grey ramp.
    for i in (16..232).step_by(6) {
        bytes.extend(format!("\x1b[48;5;{i}m ").bytes());
    }
    bytes.extend(b"\x1b[0m\r\n");
    for i in 232..=255 {
        bytes.extend(format!("\x1b[48;5;{i}m ").bytes());
    }
    bytes.extend(b"\x1b[0m\r\n");
    // 24-bit gradients, background and foreground.
    for i in 0..36u32 {
        let v = i * 255 / 35;
        bytes.extend(format!("\x1b[48;2;{v};{};{}m ", 255 - v, v / 2).bytes());
    }
    bytes.extend(b"\x1b[0m\r\n");
    for i in 0..36u32 {
        let v = i * 255 / 35;
        bytes.extend(format!("\x1b[38;2;255;{v};0m\u{2588}").bytes()); // █
    }
    bytes.extend(b"\x1b[0m");
    Scene::new(36, 6).check("colours", &bytes);
}

#[test]
fn reverse_video() {
    Scene::new(20, 3).check(
        "reverse_video",
        &with_cursor_hidden(
            b"\x1b[?5hscreen reversed\r\n\x1b[7mcell inverse\x1b[0m\r\n\x1b[31mred",
        ),
    );
}

#[test]
fn every_cursor_shape() {
    // DECSCUSR 2 block, 4 underline, 6 bar; hollow when unfocused.
    let text = |ps: u8| format!("\x1b[{ps} qab\x1b[1;2H").into_bytes();
    Scene::new(4, 1).check("cursor_block", &text(2));
    Scene::new(4, 1).check("cursor_underline", &text(4));
    Scene::new(4, 1).check("cursor_bar", &text(6));
    Scene::new(4, 1)
        .unfocused()
        .check("cursor_hollow", &text(2));
    // A block cursor on a wide character covers both cells.
    Scene::new(4, 1).check("cursor_wide", "\x1b[2 qa中\x1b[1;2H".as_bytes());
}

#[test]
fn wide_combining_and_ambiguous_characters() {
    Scene::new(24, 5).check(
        "unicode_widths",
        &with_cursor_hidden(
            "|中文|かな|한국어|\r\n\
             |e\u{301}|a\u{308}|n\u{303}|o\u{302}\u{323}|\r\n\
             |±|→|α|①|…|\r\n\
             |ab中cd|\r\n\
             0123456789abcdefghij"
                .as_bytes(),
        ),
    );
}

#[test]
fn box_drawing_blocks_and_braille() {
    Scene::new(26, 9).check(
        "box_drawing",
        &with_cursor_hidden(
            "┌─┬─┐ ┏━┳━┓ ╔═╦═╗ ╭─╮\r\n\
             │a│b│ ┃a┃b┃ ║a║b║ │c│\r\n\
             ├─┼─┤ ┣━╋━┫ ╠═╬═╣ ╰─╯\r\n\
             └─┴─┘ ┗━┻━┛ ╚═╩═╝ ╱╲╳\r\n\
             ┄┅┈┉╌╍ ┆┇┊┋╎╏ ╒╤╕╞╪╡\r\n\
             ▀▁▂▃▄▅▆▇█▉▊▋▌▍▎▏▐▔▕\r\n\
             ░▒▓ ▖▗▘▙▚▛▜▝▞▟\r\n\
             ⠁⠃⠇⡇⣇⣧⣷⣿ ⠿⢿⣀⣤\r\n\
             ╓╥╖╟╫╢╙╨╜ ╼╽╾╿"
                .as_bytes(),
        ),
    );
}

#[test]
fn nerd_font_icons_and_powerline() {
    Scene::new(30, 3).check(
        "nerd_font",
        &with_cursor_hidden(
            "\x1b[30;44m ~/src \x1b[34;42m\u{e0b0}\x1b[30m \u{e0a0} main \x1b[0;32m\u{e0b0}\x1b[0m \u{e0b1} \u{e0b3}\r\n\
             \u{f07c} \u{f113} \u{e62b} \u{f0219} \u{e7a8} \u{f023} \u{f00c}\r\n\
             \x1b[32m\u{e0b6}\x1b[30;42mab\x1b[0;32m\u{e0b4}\x1b[0m \u{e0b5}\u{e0b7} \u{e0b8}\u{e0ba}\u{e0bc}\u{e0be} \u{e0b9}\u{e0bb}"
                .as_bytes(),
        ),
    );
}

#[test]
fn hidpi_scales() {
    let bytes =
        with_cursor_hidden("box ┌─┐ ▄█ \u{e0b0} 中\r\n\x1b[4:3mcurly\x1b[0m a\u{301}".as_bytes());
    Scene::new(16, 2).scale(1.25).check("scale_1_25", &bytes);
    Scene::new(16, 2).scale(1.5).check("scale_1_5", &bytes);
    Scene::new(16, 2).scale(2.0).check("scale_2", &bytes);
}

#[test]
fn font_size_setting() {
    Scene::new(16, 2).font_size(18.0).check(
        "font_size_18",
        &with_cursor_hidden(b"size 18pt\r\nABC xyz 012"),
    );
}

#[test]
fn frames_are_deterministic() {
    let scene = Scene::new(20, 3);
    let bytes = with_cursor_hidden("\x1b[1mbold\x1b[0m 中 ┼ \u{e0b0}".as_bytes());
    assert!(scene.render(&bytes) == scene.render(&bytes));
}
