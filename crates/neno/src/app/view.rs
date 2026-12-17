//! What a window draws: neno's own title bar with the Tabs in it, banners
//! and overlays ([`WindowUi`]), over the active Tab's replica terminal or
//! a notice (connecting, failures) while there is no Session to show.
//!
//! The terminal is drawn into a frame of its own, the size of the area the
//! widgets leave it, and copied into the window's frame below the title bar
//! and banners; the widgets are drawn over that. Only what changed is
//! presented: the terminal's damaged rows, the title bar and banners when
//! the widgets changed, and the whole window while an overlay or toasts
//! cover the terminal.

use neno_render::ui::WindowUi;
use neno_render::{
    CellSize, Damage, EMBEDDED_FAMILY, FontSettings, Fonts, Frame, GridSize, Preedit, Rect,
    TerminalRenderer, UiState,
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

/// A window's renderer, its widgets, and the state it draws from.
pub(crate) struct View {
    renderer: TerminalRenderer,
    state: RenderState,
    notice: Terminal,
    notice_text: String,
    focused: bool,
    shown: Shown,
    /// Where the input method composes: the cursor cell.
    ime_cursor: Option<(u32, u32, u32, u32)>,
    /// The title bar, banners, toasts and overlays.
    ui: WindowUi,
    /// The window's frame: the terminal's frame below the widgets.
    frame: Frame,
    /// The last frame had widgets over the terminal (an overlay, toasts).
    covered: bool,
}

impl View {
    /// The view of a window of `size` physical pixels on `host`.
    pub fn new(fonts: Fonts, look: &Look, scale: f64, size: (u32, u32), host: &str) -> View {
        let font = usable_font(&fonts, &look.font);
        let mut renderer = TerminalRenderer::new(fonts, &font, scale).unwrap_or_else(|error| {
            // Only fonts without the embedded family get here.
            eprintln!("neno: {error}; using the embedded font");
            TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), scale)
                .expect("the embedded font loads")
        });
        renderer.set_bold_is_bright(look.bold_is_bright);
        let mut ui = WindowUi::new(Fonts::embedded(), scale, look.theme.chrome(), host);
        ui.set_size(size.0, size.1);
        let area = ui.terminal_area();
        let grid = renderer.grid_size(area.width, area.height);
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
            ui,
            frame: Frame::new(0, 0),
            covered: false,
        }
    }

    /// The widgets.
    pub fn ui(&self) -> &WindowUi {
        &self.ui
    }

    /// The widgets, to change them.
    pub fn ui_mut(&mut self) -> &mut WindowUi {
        &mut self.ui
    }

    /// Fits the widgets to a window of `size` physical pixels and returns
    /// the grid that fits the terminal's area below them.
    pub fn fit(&mut self, size: (u32, u32)) -> GridSize {
        self.ui.set_size(size.0, size.1);
        let area = self.ui.terminal_area();
        self.renderer.grid_size(area.width, area.height)
    }

    pub fn cell_size(&self) -> CellSize {
        self.renderer.cell_size()
    }

    pub fn set_scale(&mut self, scale: f64) {
        self.renderer.set_scale(scale);
        self.ui.set_scale(scale);
    }

    /// Draws with `font` from now on (the next frame in full); the cell
    /// size may change.
    pub fn set_font(&mut self, font: &FontSettings) {
        let font = usable_font(self.renderer.fonts(), font);
        if let Err(error) = self.renderer.set_font(&font) {
            eprintln!("neno: {error}; keeping the font");
        }
    }

    /// Draws the notice in a new Theme's colours, and the widgets in its
    /// chrome colours; the next frame is drawn in full.
    pub fn set_look_colors(&mut self, colors: &DefaultColors, chrome: &neno_theme::Chrome) {
        let _ = self.notice.set_default_colors(colors);
        self.ui.set_chrome(chrome);
        self.invalidate();
    }

    /// Draws bold text in colours 0–7 in colours 8–15, or not.
    pub fn set_bold_is_bright(&mut self, on: bool) {
        self.renderer.set_bold_is_bright(on);
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.ui.set_focused(focused);
    }

    /// Shows an input method's composing text at the cursor; empty when
    /// it stopped composing.
    pub fn set_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        let preedit = (!text.is_empty()).then(|| Preedit::new(text, cursor));
        self.renderer.set_preedit(preedit);
    }

    /// Where the grid of `grid` cells is drawn in the terminal area, for
    /// placing pointer events (in the area's coordinates) on cells.
    pub fn mouse_geometry(&self, grid: GridSize) -> MouseGeometry {
        let area = self.ui.terminal_area();
        let size = (area.width, area.height);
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
        if text != self.notice_text {
            self.notice_text = text.to_owned();
            self.write_notice();
        }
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

    /// Draws `source` below the widgets and presents what changed.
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
        self.ui.set_size(width, height);
        let area = self.ui.terminal_area();
        let ui = UiState {
            width: area.width,
            height: area.height,
            focused: self.focused,
            // A steady cursor: blinking needs a timer (ticket 22), and an
            // idle window must not wake.
            cursor_blink_on: true,
        };
        let terminal_damage = self.renderer.render(&ui, &mut self.state);
        let resized = (self.frame.width(), self.frame.height()) != (width, height);
        if resized {
            self.frame = Frame::new(width, height);
        }
        let covering = self.ui.overlay().is_some() || self.ui.toasts().visible().next().is_some();
        let widgets = self.ui.is_dirty();
        let changed = widgets || !terminal_damage.is_empty();
        let damage =
            if resized || terminal_damage.is_full() || ((covering || self.covered) && changed) {
                // Widgets over the terminal (or that were over it): put the
                // whole window together again.
                self.frame.blit(self.renderer.frame(), area.x, area.y);
                self.ui.draw(&mut self.frame);
                Damage::full(width, height)
            } else {
                let mut rects: Vec<Rect> = Vec::new();
                for rect in terminal_damage.rects() {
                    let (x, y) = (area.x + rect.x, area.y + rect.y);
                    self.frame.blit_rect(self.renderer.frame(), *rect, x, y);
                    rects.push(Rect::new(x, y, rect.width, rect.height));
                }
                if widgets {
                    // Without an overlay or toasts, the widgets are the title
                    // bar and banners above the terminal.
                    self.ui.draw(&mut self.frame);
                    rects.push(Rect::new(0, 0, width, area.y));
                }
                Damage::of(rects)
            };
        self.covered = covering;
        surface.present(&self.frame, &damage)?;
        // A dialog's or menu's text field has the input method while it is
        // open ([`super::Connection`] points it there).
        let cursor = self.cursor_cell().filter(|_| self.ui.ime().is_none());
        if cursor.is_some() && cursor != self.ime_cursor {
            self.ime_cursor = cursor;
            if let Some(cell) = cursor {
                surface.set_ime_cursor(cell);
            }
        }
        Ok(())
    }

    /// The cursor's cell in physical pixels in the window, as last drawn.
    pub fn cursor_cell(&self) -> Option<(u32, u32, u32, u32)> {
        let position = self.state.cursor().position?;
        let (x, y, width, height) = self.cell_at(position.x, position.y);
        Some((x, y, width, height))
    }

    /// Where input methods compose before anything is drawn: the first
    /// cell.
    pub fn first_cell(&self) -> (u32, u32, u32, u32) {
        self.cell_at(0, 0)
    }

    /// The space between the terminal area's edges and its cells.
    pub fn padding(&self) -> u32 {
        self.renderer.padding()
    }

    /// Cell `(col, row)` of the terminal in physical pixels in the window.
    fn cell_at(&self, col: u16, row: u16) -> (u32, u32, u32, u32) {
        let cell = self.renderer.cell_size();
        let padding = self.renderer.padding();
        let area = self.ui.terminal_area();
        (
            area.x + padding + u32::from(col) * cell.width,
            area.y + padding + u32::from(row) * cell.height,
            cell.width,
            cell.height,
        )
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
