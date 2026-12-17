//! What a window draws: the active Tab's replica terminal, or a notice
//! (connecting, failures) while there is no Session to show.

use neno_render::{
    CellSize, EMBEDDED_FAMILY, FontSettings, Fonts, GridSize, Preedit, TerminalRenderer, UiState,
};
use neno_vt::{DefaultColors, MouseGeometry, RenderState, Terminal};

use super::look::Look;
use super::surface::Surface;

/// What to draw.
pub(crate) enum Source<'a> {
    /// The notice.
    Notice,
    /// A Tab's terminal.
    Tab(u64, &'a mut Terminal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Nothing,
    Notice,
    Tab(u64),
}

/// A window's renderer and the state it draws from.
pub(crate) struct View {
    renderer: TerminalRenderer,
    state: RenderState,
    notice: Terminal,
    notice_text: String,
    focused: bool,
    shown: Shown,
    /// Where the input method composes: the cursor cell.
    ime_cursor: Option<(u32, u32, u32, u32)>,
}

impl View {
    pub fn new(fonts: Fonts, look: &Look, scale: f64, size: (u32, u32)) -> View {
        let font = usable_font(&fonts, &look.font);
        let mut renderer = TerminalRenderer::new(fonts, &font, scale).unwrap_or_else(|error| {
            // Only fonts without the embedded family get here.
            eprintln!("neno: {error}; using the embedded font");
            TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), scale)
                .expect("the embedded font loads")
        });
        renderer.set_bold_is_bright(look.bold_is_bright);
        let grid = renderer.grid_size(size.0, size.1);
        let mut notice = Terminal::new(grid.cols, grid.rows).expect("a terminal");
        let _ = notice.set_default_colors(&look.default_colors());
        View {
            renderer,
            state: RenderState::new().expect("a render state"),
            notice,
            notice_text: String::new(),
            focused: true,
            shown: Shown::Nothing,
            ime_cursor: None,
        }
    }

    /// The grid that fits a surface of `size` physical pixels.
    pub fn grid(&self, size: (u32, u32)) -> GridSize {
        self.renderer.grid_size(size.0, size.1)
    }

    pub fn cell_size(&self) -> CellSize {
        self.renderer.cell_size()
    }

    pub fn set_scale(&mut self, scale: f64) {
        self.renderer.set_scale(scale);
    }

    /// Draws with `font` from now on (the next frame in full); the cell
    /// size may change.
    pub fn set_font(&mut self, font: &FontSettings) {
        let font = usable_font(self.renderer.fonts(), font);
        if let Err(error) = self.renderer.set_font(&font) {
            eprintln!("neno: {error}; keeping the font");
        }
    }

    /// Draws the notice in a new Theme's colours; the next frame is drawn
    /// in full.
    pub fn set_colors(&mut self, colors: &DefaultColors) {
        let _ = self.notice.set_default_colors(colors);
        self.renderer.invalidate();
    }

    /// Draws bold text in colours 0–7 in colours 8–15, or not.
    pub fn set_bold_is_bright(&mut self, on: bool) {
        self.renderer.set_bold_is_bright(on);
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Shows an input method's composing text at the cursor; empty when
    /// it stopped composing.
    pub fn set_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        let preedit = (!text.is_empty()).then(|| Preedit::new(text, cursor));
        self.renderer.set_preedit(preedit);
    }

    /// Where the grid of `grid` cells is drawn on a surface of `size`, for
    /// placing pointer events on cells.
    pub fn mouse_geometry(&self, size: (u32, u32), grid: GridSize) -> MouseGeometry {
        let cell = self.renderer.cell_size();
        let padding = self.renderer.padding();
        let used_width = padding + u32::from(grid.cols) * cell.width;
        let used_height = padding + u32::from(grid.rows) * cell.height;
        MouseGeometry {
            width: size.0,
            height: size.1,
            cell_width: cell.width.max(1),
            cell_height: cell.height.max(1),
            padding_left: padding,
            padding_top: padding,
            padding_right: size.0.saturating_sub(used_width),
            padding_bottom: size.1.saturating_sub(used_height),
        }
    }

    /// Draws everything again next time (the terminal shown was replaced).
    pub fn invalidate(&mut self) {
        self.renderer.invalidate();
    }

    /// Shows `text` while there is no Session to show; lines end in `\n`.
    pub fn set_notice(&mut self, text: &str) {
        self.notice_text = text.to_owned();
        self.write_notice();
    }

    /// Fits the notice to a new grid.
    pub fn fit_notice(&mut self, grid: GridSize) {
        let cell = self.renderer.cell_size();
        let _ = self
            .notice
            .resize_with_cell_size(grid.cols, grid.rows, cell.width, cell.height);
        self.write_notice();
    }

    fn write_notice(&mut self) {
        // Clear the screen and scrollback, home, cursor off.
        let mut bytes = b"\x1b[H\x1b[2J\x1b[3J\x1b[?25l".to_vec();
        bytes.extend(self.notice_text.replace('\n', "\r\n").into_bytes());
        self.notice.write(&bytes);
    }

    pub fn notice_text(&self) -> String {
        self.notice.screen_text().unwrap_or_default()
    }

    /// Draws `source` and presents what changed.
    pub fn draw(&mut self, surface: &mut dyn Surface, source: Source<'_>) -> Result<(), String> {
        let (shown, terminal) = match source {
            Source::Notice => (Shown::Notice, &mut self.notice),
            Source::Tab(id, terminal) => (Shown::Tab(id), terminal),
        };
        if shown != self.shown {
            self.renderer.invalidate();
            self.shown = shown;
        }
        self.state
            .update(terminal)
            .map_err(|error| error.to_string())?;
        let (width, height) = surface.size();
        let ui = UiState {
            width,
            height,
            focused: self.focused,
            // A steady cursor: blinking needs a timer (ticket 22), and an
            // idle window must not wake.
            cursor_blink_on: true,
        };
        let damage = self.renderer.render(&ui, &mut self.state);
        surface.present(self.renderer.frame(), &damage)?;
        let cursor = self.cursor_cell();
        if cursor.is_some() && cursor != self.ime_cursor {
            self.ime_cursor = cursor;
            if let Some(cell) = cursor {
                surface.set_ime_cursor(cell);
            }
        }
        Ok(())
    }

    /// The cursor's cell in physical pixels, as last drawn.
    fn cursor_cell(&self) -> Option<(u32, u32, u32, u32)> {
        let position = self.state.cursor().position?;
        let cell = self.renderer.cell_size();
        let padding = self.renderer.padding();
        Some((
            padding + u32::from(position.x) * cell.width,
            padding + u32::from(position.y) * cell.height,
            cell.width,
            cell.height,
        ))
    }

    /// Where input methods compose before anything is drawn: the first
    /// cell.
    pub fn first_cell(&self) -> (u32, u32, u32, u32) {
        let cell = self.renderer.cell_size();
        let padding = self.renderer.padding();
        (padding, padding, cell.width, cell.height)
    }
}

/// `font`, or what the fonts can draw instead: the embedded family in
/// place of one that isn't installed, at the size asked for.
fn usable_font(fonts: &Fonts, font: &FontSettings) -> FontSettings {
    let (usable, problem) = fonts.usable(font);
    if let Some(problem) = problem {
        eprintln!("neno: {problem}; using {EMBEDDED_FAMILY}");
    }
    usable
}
