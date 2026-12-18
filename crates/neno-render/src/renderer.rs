//! The terminal renderer: draws a libghostty-vt render state into a frame,
//! redrawing only the rows that changed.

use cosmic_text::{SwashContent, Weight, fontdb};
use neno_vt::{
    Cell, CellWidth, Colors, CursorStyle, Dirty, RenderState, Rgb, StyleColor, Underline,
};

use crate::fonts::{EMBEDDED_FAMILY, FontError, FontSettings, Fonts};
use crate::frame::{Frame, Rect, mix};
use crate::glyphs::GlyphCache;
use crate::preedit::Preedit;

/// Padding around the grid, in logical pixels.
const PADDING: f64 = 4.0;

/// The size of one cell in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellSize {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

/// A terminal size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
}

/// What the window around the terminal looks like right now: everything a
/// frame depends on that isn't terminal state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiState {
    /// Frame width in physical pixels (the window's surface size).
    pub width: u32,
    /// Frame height in physical pixels.
    pub height: u32,
    /// The window has keyboard focus. An unfocused window draws the cursor
    /// as an outline.
    pub focused: bool,
    /// The blink phase of a blinking cursor: `false` hides it.
    pub cursor_blink_on: bool,
}

impl UiState {
    /// A focused window of `width × height` pixels with the cursor shown.
    pub fn new(width: u32, height: u32) -> UiState {
        UiState {
            width,
            height,
            focused: true,
            cursor_blink_on: true,
        }
    }
}

/// The parts of the frame a render changed, for presenting with damage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Damage {
    rects: Vec<Rect>,
    full: bool,
}

impl Damage {
    /// The whole of a `width × height` frame changed (nothing, if it has
    /// no pixels).
    pub fn full(width: u32, height: u32) -> Damage {
        let rect = Rect::new(0, 0, width, height);
        Damage {
            rects: if rect.is_empty() {
                Vec::new()
            } else {
                vec![rect]
            },
            full: true,
        }
    }

    /// These rectangles changed: top to bottom, with rectangles of the
    /// same columns that touch or overlap merged, and empty ones left
    /// out. For a frame put together from parts (a window's terminal and
    /// its widgets).
    pub fn of(rects: impl IntoIterator<Item = Rect>) -> Damage {
        let mut parts: Vec<Rect> = rects.into_iter().filter(|r| !r.is_empty()).collect();
        parts.sort_by_key(|r| (r.y, r.x));
        let mut merged: Vec<Rect> = Vec::with_capacity(parts.len());
        for rect in parts {
            if let Some(last) = merged.last_mut()
                && (last.x, last.width) == (rect.x, rect.width)
                && rect.y <= last.y + last.height
            {
                last.height = last.height.max(rect.y + rect.height - last.y);
                continue;
            }
            merged.push(rect);
        }
        Damage {
            rects: merged,
            full: false,
        }
    }

    /// Nothing changed: there's nothing to present.
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    /// The whole frame was redrawn.
    pub fn is_full(&self) -> bool {
        self.full
    }

    /// The changed rectangles, top to bottom, not overlapping.
    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }
}

#[derive(Clone, Copy, Debug)]
struct Metrics {
    font_px: f32,
    cell_w: u32,
    cell_h: u32,
    baseline: i32,
    underline_top: i32,
    strikeout_top: i32,
    /// Light line and underline thickness.
    thickness: u32,
    cursor_thickness: u32,
    padding: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorShape {
    Block,
    Hollow,
    Bar,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DrawnCursor {
    row: u16,
    col: u16,
    shape: CursorShape,
    color: Rgb,
}

/// Draws terminal frames on the CPU.
pub struct TerminalRenderer {
    fonts: Fonts,
    font: FontSettings,
    family: String,
    scale: f64,
    metrics: Metrics,
    glyphs: GlyphCache,
    frame: Frame,
    needs_full: bool,
    last_cursor: Option<DrawnCursor>,
    cells: Vec<Cell>,
    bold_is_bright: bool,
    /// An input method's composing text, drawn at the cursor.
    preedit: Option<Preedit>,
    /// The row it was last drawn on, and whether it changed since.
    preedit_row: Option<u16>,
    preedit_changed: bool,
}

impl TerminalRenderer {
    /// A renderer using `fonts`, with the font settings `font`, for a
    /// display with this scale factor (1.0, 1.25, 2.0, ...).
    pub fn new(
        fonts: Fonts,
        font: &FontSettings,
        scale: f64,
    ) -> Result<TerminalRenderer, FontError> {
        let mut fonts = fonts;
        let family = resolve_family(&fonts, font)?;
        let metrics = compute_metrics(&mut fonts, &family, font.size, scale);
        Ok(TerminalRenderer {
            glyphs: GlyphCache::new(family.clone(), metrics.font_px),
            fonts,
            font: font.clone(),
            family,
            scale,
            metrics,
            frame: Frame::new(0, 0),
            needs_full: true,
            last_cursor: None,
            cells: Vec::new(),
            bold_is_bright: false,
            preedit: None,
            preedit_row: None,
            preedit_changed: false,
        })
    }

    /// Changes the font family or size. The next frame is drawn in full,
    /// and the grid size may change: check [`TerminalRenderer::grid_size`].
    pub fn set_font(&mut self, font: &FontSettings) -> Result<(), FontError> {
        let family = resolve_family(&self.fonts, font)?;
        self.font = font.clone();
        self.family = family;
        self.reload();
        Ok(())
    }

    /// Changes the display scale factor (the window moved to another
    /// monitor, or the desktop's scale changed).
    pub fn set_scale(&mut self, scale: f64) {
        if scale != self.scale {
            self.scale = scale;
            self.reload();
        }
    }

    /// Draws bold text in colours 0–7 in colours 8–15 (`true`), or in its
    /// own colour (`false`, the default). libghostty-vt resolves colours
    /// without it. A change redraws the next frame in full.
    pub fn set_bold_is_bright(&mut self, on: bool) {
        if on != self.bold_is_bright {
            self.bold_is_bright = on;
            self.needs_full = true;
        }
    }

    /// Whether bold text in colours 0–7 is drawn in colours 8–15.
    pub fn bold_is_bright(&self) -> bool {
        self.bold_is_bright
    }

    /// The font settings in use.
    pub fn font(&self) -> &FontSettings {
        &self.font
    }

    /// The fonts this renderer can use.
    pub fn fonts(&self) -> &Fonts {
        &self.fonts
    }

    /// The scale factor in use.
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// The size of one cell in physical pixels: whole pixels, so the grid
    /// stays aligned at every scale factor.
    pub fn cell_size(&self) -> CellSize {
        CellSize {
            width: self.metrics.cell_w,
            height: self.metrics.cell_h,
        }
    }

    /// The padding around the grid, in physical pixels.
    pub fn padding(&self) -> u32 {
        self.metrics.padding
    }

    /// How many cells fit in a surface of `width × height` physical
    /// pixels (at least one each way). Resize the terminal (and the
    /// Session) to this.
    pub fn grid_size(&self, width: u32, height: u32) -> GridSize {
        let m = &self.metrics;
        let cols = width.saturating_sub(2 * m.padding) / m.cell_w;
        let rows = height.saturating_sub(2 * m.padding) / m.cell_h;
        GridSize {
            cols: cols.clamp(1, u32::from(u16::MAX)) as u16,
            rows: rows.clamp(1, u32::from(u16::MAX)) as u16,
        }
    }

    /// The last frame drawn.
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// Shows an input method's composing text at the cursor (`None` when
    /// it stopped composing), from the next render on.
    pub fn set_preedit(&mut self, preedit: Option<Preedit>) {
        let preedit = preedit.filter(|p| !p.is_empty());
        if preedit != self.preedit {
            self.preedit = preedit;
            self.preedit_changed = true;
        }
    }

    /// Forgets the last frame, so the next render draws everything (for
    /// instance after the window was hidden).
    pub fn invalidate(&mut self) {
        self.needs_full = true;
    }

    /// Draws the rows of `state` that changed since the last render (all of
    /// them after a resize, a font or scale change, or a global change in
    /// the terminal), then marks `state` clean. `state` must have been
    /// updated from the terminal.
    pub fn render(&mut self, ui: &UiState, state: &mut RenderState) -> Damage {
        let resized = self.frame.width() != ui.width || self.frame.height() != ui.height;
        if resized {
            self.frame.resize(ui.width, ui.height);
        }
        let full = self.needs_full || resized || state.dirty() == Dirty::Full;
        let colors = state.colors();
        // Composing text sits at the terminal's cursor and replaces it
        // (with a bar where the input method's caret is).
        let preedit_at = self.preedit.as_ref().and(state.cursor().position).map(|p| {
            (
                p.y,
                if p.wide_tail {
                    p.x.saturating_sub(1)
                } else {
                    p.x
                },
            )
        });
        let cursor = match (&self.preedit, preedit_at) {
            (Some(preedit), Some((row, col))) => {
                preedit.caret(state.size().0, col).map(|col| DrawnCursor {
                    row,
                    col,
                    shape: CursorShape::Bar,
                    color: colors.cursor.unwrap_or(colors.foreground),
                })
            }
            _ => self.drawn_cursor(ui, state),
        };
        let cursor_moved = cursor != self.last_cursor;
        let preedit_moved = std::mem::take(&mut self.preedit_changed)
            || preedit_at.map(|p| p.0) != self.preedit_row;
        let mut extra = [
            self.last_cursor.map(|c| c.row),
            cursor.map(|c| c.row),
            None,
            None,
        ];
        if preedit_moved {
            extra[2] = self.preedit_row;
            extra[3] = preedit_at.map(|p| p.0);
        }

        if full {
            self.frame.fill(colors.background);
        }
        let mut drawn: Vec<u16> = Vec::new();
        let mut cells = std::mem::take(&mut self.cells);
        if ui.width > 0
            && ui.height > 0
            && let Ok(mut rows) = state.rows()
        {
            while let Some(y) = rows.next() {
                let moved = cursor_moved && extra[..2].contains(&Some(y));
                let needed = full || rows.is_dirty() || moved || extra[2..].contains(&Some(y));
                if !needed || rows.cells(&mut cells).is_err() {
                    continue;
                }
                if let (Some(preedit), Some((row, col))) = (&self.preedit, preedit_at)
                    && row == y
                {
                    preedit.overlay(&mut cells, col);
                }
                let row_cursor = cursor.filter(|c| c.row == y);
                self.draw_row(y, &cells, &colors, row_cursor);
                drawn.push(y);
            }
        }
        self.cells = cells;
        state.clean();
        self.last_cursor = cursor;
        self.preedit_row = preedit_at.map(|p| p.0);
        self.needs_full = false;

        if full {
            let rects = if ui.width > 0 && ui.height > 0 {
                vec![Rect::new(0, 0, ui.width, ui.height)]
            } else {
                Vec::new()
            };
            return Damage { rects, full: true };
        }
        Damage {
            rects: self.row_rects(&drawn),
            full: false,
        }
    }

    fn reload(&mut self) {
        self.metrics = compute_metrics(&mut self.fonts, &self.family, self.font.size, self.scale);
        self.glyphs = GlyphCache::new(self.family.clone(), self.metrics.font_px);
        self.needs_full = true;
    }

    fn drawn_cursor(&self, ui: &UiState, state: &RenderState) -> Option<DrawnCursor> {
        let cursor = state.cursor();
        let position = cursor.position?;
        if !cursor.visible {
            return None;
        }
        let shape = if !ui.focused {
            CursorShape::Hollow
        } else {
            if cursor.blinking && !ui.cursor_blink_on {
                return None;
            }
            match cursor.style {
                CursorStyle::Block => CursorShape::Block,
                CursorStyle::BlockHollow => CursorShape::Hollow,
                CursorStyle::Bar => CursorShape::Bar,
                CursorStyle::Underline => CursorShape::Underline,
            }
        };
        let colors = state.colors();
        let col = if position.wide_tail {
            position.x.saturating_sub(1)
        } else {
            position.x
        };
        Some(DrawnCursor {
            row: position.y,
            col,
            shape,
            color: colors.cursor.unwrap_or(colors.foreground),
        })
    }

    /// Damage rectangles for the drawn rows, merging neighbours.
    fn row_rects(&self, rows: &[u16]) -> Vec<Rect> {
        let mut rects: Vec<Rect> = Vec::new();
        for &y in rows {
            let Some(rect) = self.row_rect(y) else {
                continue;
            };
            if let Some(last) = rects.last_mut()
                && last.y + last.height == rect.y
            {
                last.height += rect.height;
                continue;
            }
            rects.push(rect);
        }
        rects
    }

    /// The pixel rows of grid row `y`, full frame width, clipped.
    fn row_rect(&self, y: u16) -> Option<Rect> {
        let m = &self.metrics;
        let top = m.padding + u32::from(y) * m.cell_h;
        if top >= self.frame.height() {
            return None;
        }
        let height = m.cell_h.min(self.frame.height() - top);
        Some(Rect::new(0, top, self.frame.width(), height))
    }

    fn draw_row(&mut self, y: u16, cells: &[Cell], colors: &Colors, cursor: Option<DrawnCursor>) {
        let Some(row) = self.row_rect(y) else {
            return;
        };
        let m = self.metrics;
        let (cw, ch) = (m.cell_w as i32, m.cell_h as i32);
        let row_top = row.y as i32;
        let pad = m.padding as i32;
        self.frame.fill_rect(
            0,
            row_top,
            row.width as i32,
            row.height as i32,
            colors.background,
            row,
        );

        // Resolve every cell's colours once.
        let mut resolved: Vec<(Rgb, Rgb)> = Vec::with_capacity(cells.len());
        for (x, cell) in cells.iter().enumerate() {
            let block = cursor
                .filter(|c| c.shape == CursorShape::Block && usize::from(c.col) == x)
                .map(|c| c.color);
            resolved.push(cell_colors(cell, colors, block, self.bold_is_bright));
        }

        // Backgrounds.
        for (x, cell) in cells.iter().enumerate() {
            if cell.width == CellWidth::SpacerTail {
                continue;
            }
            let bg = resolved[x].1;
            if bg != colors.background {
                let span = span_cells(cell) * cw;
                self.frame
                    .fill_rect(pad + x as i32 * cw, row_top, span, ch, bg, row);
            }
        }

        // Text.
        for (x, cell) in cells.iter().enumerate() {
            if cell.text.is_empty()
                || cell.style.invisible
                || matches!(cell.width, CellWidth::SpacerTail | CellWidth::SpacerHead)
            {
                continue;
            }
            let fg = resolved[x].0;
            let cell_x = pad + x as i32 * cw;
            let span = (span_cells(cell) * cw) as u32;
            self.draw_text(cell, cell_x, row_top, span, fg, row);
        }

        // Decorations.
        for (x, cell) in cells.iter().enumerate() {
            if matches!(cell.width, CellWidth::SpacerTail) || cell.style.invisible {
                continue;
            }
            let fg = resolved[x].0;
            let cell_x = pad + x as i32 * cw;
            let span = span_cells(cell) * cw;
            self.draw_decorations(cell, colors, cell_x, row_top, span, fg, row);
        }

        // The cursor, when it isn't a block (a block cursor was drawn as
        // the cell's colours).
        if let Some(cursor) = cursor {
            let x = usize::from(cursor.col);
            let span = cells.get(x).map_or(1, span_cells) * cw;
            let cell_x = pad + x as i32 * cw;
            let t = m.cursor_thickness as i32;
            match cursor.shape {
                CursorShape::Block => {}
                CursorShape::Bar => self
                    .frame
                    .fill_rect(cell_x, row_top, t, ch, cursor.color, row),
                CursorShape::Underline => {
                    self.frame
                        .fill_rect(cell_x, row_top + ch - t, span, t, cursor.color, row)
                }
                CursorShape::Hollow => {
                    let t = m.thickness.max(1) as i32;
                    let f = &mut self.frame;
                    f.fill_rect(cell_x, row_top, span, t, cursor.color, row);
                    f.fill_rect(cell_x, row_top + ch - t, span, t, cursor.color, row);
                    f.fill_rect(cell_x, row_top, t, ch, cursor.color, row);
                    f.fill_rect(cell_x + span - t, row_top, t, ch, cursor.color, row);
                }
            }
        }
    }

    fn draw_text(
        &mut self,
        cell: &Cell,
        cell_x: i32,
        row_top: i32,
        span: u32,
        fg: Rgb,
        clip: Rect,
    ) {
        let m = self.metrics;
        let mut chars = cell.text.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && let Some(mask) = self.glyphs.sprite(c, span, m.cell_h, m.thickness)
        {
            self.frame
                .blend_mask(cell_x, row_top, &mask, span, fg, clip);
            return;
        }
        let glyphs = self.glyphs.shape(
            &mut self.fonts.system,
            &cell.text,
            cell.style.bold,
            cell.style.italic,
            span,
        );
        let baseline = row_top + m.baseline;
        for g in glyphs.iter() {
            let Some(image) = self.glyphs.raster(&mut self.fonts.system, g.key) else {
                continue;
            };
            let x = cell_x + g.dx + image.placement.left;
            let y = baseline + g.dy - image.placement.top;
            let w = image.placement.width;
            match image.content {
                SwashContent::Mask => self.frame.blend_mask(x, y, &image.data, w, fg, clip),
                SwashContent::Color => self.frame.blend_rgba(x, y, &image.data, w, clip),
                SwashContent::SubpixelMask => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_decorations(
        &mut self,
        cell: &Cell,
        colors: &Colors,
        cell_x: i32,
        row_top: i32,
        span: i32,
        fg: Rgb,
        clip: Rect,
    ) {
        let m = self.metrics;
        let style = &cell.style;
        let t = m.thickness.max(1) as i32;
        let ch = m.cell_h as i32;
        let f = &mut self.frame;
        if style.underline != Underline::None {
            let color = style.underline_color.resolve(&colors.palette).unwrap_or(fg);
            let top = row_top + m.underline_top.clamp(0, ch - t);
            match style.underline {
                Underline::Single => f.fill_rect(cell_x, top, span, t, color, clip),
                Underline::Double => {
                    let top = (top + 2 * t).min(row_top + ch - t) - 2 * t;
                    f.fill_rect(cell_x, top, span, t, color, clip);
                    f.fill_rect(cell_x, top + 2 * t, span, t, color, clip);
                }
                Underline::Dotted => {
                    let step = 2 * t;
                    let mut x = cell_x - cell_x.rem_euclid(step);
                    while x < cell_x + span {
                        let x0 = x.max(cell_x);
                        let x1 = (x + t).min(cell_x + span);
                        if x1 > x0 {
                            f.fill_rect(x0, top, x1 - x0, t, color, clip);
                        }
                        x += step;
                    }
                }
                Underline::Dashed => {
                    let cw = m.cell_w as i32;
                    let gap = (cw / 4).max(1);
                    let mut x = cell_x;
                    while x < cell_x + span {
                        f.fill_rect(x + gap / 2, top, cw - gap, t, color, clip);
                        x += cw;
                    }
                }
                Underline::Curly => {
                    let amp = (t as f32).max(ch as f32 / 14.0);
                    let centre = (top as f32 + t as f32 / 2.0)
                        .min((row_top + ch) as f32 - amp - t as f32 / 2.0);
                    let period = m.cell_w as f32;
                    let mut mask = Vec::with_capacity(span as usize * ch as usize);
                    for py in 0..ch {
                        for px in 0..span {
                            let x = (cell_x + px) as f32 + 0.5;
                            let yc = centre + amp * (2.0 * std::f32::consts::PI * x / period).sin();
                            let d = ((row_top + py) as f32 + 0.5 - yc).abs();
                            let a = (t as f32 / 2.0 + 0.5 - d).clamp(0.0, 1.0);
                            mask.push((a * 255.0).round() as u8);
                        }
                    }
                    f.blend_mask(cell_x, row_top, &mask, span as u32, color, clip);
                }
                Underline::None => {}
            }
        }
        if style.strikethrough {
            let top = row_top + m.strikeout_top.clamp(0, ch - t);
            f.fill_rect(cell_x, top, span, t, fg, clip);
        }
        if style.overline {
            f.fill_rect(cell_x, row_top, span, t, fg, clip);
        }
    }
}

fn span_cells(cell: &Cell) -> i32 {
    if cell.width == CellWidth::Wide { 2 } else { 1 }
}

/// A cell's `(foreground, background)` after bold brightening, inverse,
/// selection, faint and a block cursor on it.
fn cell_colors(
    cell: &Cell,
    colors: &Colors,
    block_cursor: Option<Rgb>,
    bold_is_bright: bool,
) -> (Rgb, Rgb) {
    let mut fg = cell.fg.unwrap_or(colors.foreground);
    if bold_is_bright
        && cell.style.bold
        && let StyleColor::Palette(index @ 0..=7) = cell.style.fg
    {
        // The palette as the terminal has it: with colours programs set.
        fg = colors.palette[usize::from(index) + 8];
    }
    let mut bg = cell.bg.unwrap_or(colors.background);
    if cell.style.inverse {
        std::mem::swap(&mut fg, &mut bg);
    }
    if cell.selected {
        std::mem::swap(&mut fg, &mut bg);
    }
    if cell.style.faint {
        fg = mix(fg, bg, 128);
    }
    if let Some(cursor) = block_cursor {
        fg = if bg == cursor { colors.background } else { bg };
        bg = cursor;
    }
    (fg, bg)
}

fn resolve_family(fonts: &Fonts, font: &FontSettings) -> Result<String, FontError> {
    if !(font.size.is_finite() && font.size > 0.0) {
        return Err(FontError::InvalidSize);
    }
    let wanted = font.family.as_deref().unwrap_or(EMBEDDED_FAMILY);
    fonts
        .canonical_family(wanted)
        .ok_or_else(|| FontError::UnknownFamily(wanted.to_owned()))
}

fn compute_metrics(fonts: &mut Fonts, family: &str, size_pt: f32, scale: f64) -> Metrics {
    let font_px = (f64::from(size_pt) * 96.0 / 72.0 * scale) as f32;
    let padding = (PADDING * scale).round() as u32;
    let query = fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        weight: fontdb::Weight::NORMAL,
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    };
    let font = fonts
        .system
        .db()
        .query(&query)
        .and_then(|id| fonts.system.get_font(id, Weight::NORMAL));
    let Some(font) = font else {
        // The family was found by name, so this only happens for a font
        // file that can't be parsed; fall back to plausible metrics.
        let cell_w = (font_px * 0.6).round().max(1.0) as u32;
        let cell_h = (font_px * 1.3).ceil().max(1.0) as u32;
        return Metrics {
            font_px,
            cell_w,
            cell_h,
            baseline: (font_px).round() as i32,
            underline_top: (font_px * 1.1).round() as i32,
            strikeout_top: (font_px * 0.7).round() as i32,
            thickness: 1,
            cursor_thickness: (1.5 * scale).round().max(1.0) as u32,
            padding,
        };
    };
    let swash = font.as_swash();
    let fm = swash.metrics(&[]).scale(font_px);
    let glyph = swash.charmap().map('M');
    let advance = swash.glyph_metrics(&[]).scale(font_px).advance_width(glyph);
    let cell_w = advance.round().max(1.0) as u32;
    let line = fm.ascent + fm.descent + fm.leading;
    let cell_h = line.ceil().max(1.0) as u32;
    let baseline = (fm.ascent + (cell_h as f32 - line) / 2.0 + fm.leading / 2.0).round() as i32;
    let thickness = fm.stroke_size.round().max(1.0) as u32;
    let underline_top = baseline - fm.underline_offset.round() as i32;
    let strikeout_top = baseline - fm.strikeout_offset.round() as i32;
    Metrics {
        font_px,
        cell_w,
        cell_h,
        baseline,
        underline_top,
        strikeout_top,
        thickness,
        cursor_thickness: (1.5 * scale).round().max(1.0) as u32,
        padding,
    }
}

#[cfg(test)]
mod tests {
    use neno_vt::{RenderState, Terminal};

    use super::*;

    /// Text drawn a second time comes from the glyph cache: it is neither
    /// shaped nor rasterised again.
    #[test]
    fn text_drawn_again_comes_from_the_glyph_cache() {
        let mut renderer =
            TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
        let cell = renderer.cell_size();
        let pad = renderer.padding();
        let ui = UiState::new(pad * 2 + cell.width * 20, pad * 2 + cell.height * 3);
        let mut terminal = Terminal::new(20, 3).unwrap();
        let mut state = RenderState::new().unwrap();

        terminal.write(b"\x1b[?25lneno abc");
        state.update(&mut terminal).unwrap();
        renderer.render(&ui, &mut state);
        let first = renderer.glyphs.stats();
        // "neno abc": n, e, o, a, b, c (the space draws nothing).
        assert!(first.shaped_misses >= 6, "{first:?}");
        assert!(first.raster_misses >= 6, "{first:?}");

        // The same text on another row: drawn again, all from the cache.
        terminal.write(b"\r\nneno abc");
        state.update(&mut terminal).unwrap();
        renderer.render(&ui, &mut state);
        let second = renderer.glyphs.stats();
        assert_eq!(second.shaped_misses, first.shaped_misses, "{second:?}");
        assert_eq!(second.raster_misses, first.raster_misses, "{second:?}");
        assert!(
            second.shaped_hits - first.shaped_hits >= 7,
            "every grapheme of the second row is a hit: {first:?} {second:?}"
        );
        assert!(
            second.raster_hits - first.raster_hits >= 7,
            "{first:?} {second:?}"
        );
    }
}
