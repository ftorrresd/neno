//! The render state: a copy of a terminal's screen for drawing one frame.
//!
//! Update it from a [`Terminal`] whenever a frame is due, read the colours,
//! the cursor and the rows that changed, draw them, then call
//! [`RenderState::clean`]. Only rows changed since the last clean are
//! reported dirty, so a renderer can redraw just those.

use std::ptr::NonNull;

use crate::alloc::rust_allocator;
use crate::ffi::{GHOSTTY_NO_VALUE, GHOSTTY_OUT_OF_SPACE, GHOSTTY_SUCCESS};
use crate::ffi_render as ffi;
use crate::{Error, Terminal, check};

/// An sRGB colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// A colour from its three channels.
    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    pub(crate) fn from_ffi(c: ffi::GhosttyColorRgb) -> Rgb {
        Rgb::new(c.r, c.g, c.b)
    }

    pub(crate) fn to_ffi(self) -> ffi::GhosttyColorRgb {
        ffi::GhosttyColorRgb {
            r: self.r,
            g: self.g,
            b: self.b,
        }
    }
}

/// How much of the frame changed since the render state was last cleaned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dirty {
    /// Nothing changed; the last frame is still right.
    Clean,
    /// Some rows changed; [`Rows::next_dirty`] visits them.
    Partial,
    /// Something global changed (size, colours, screen switch): redraw all.
    Full,
}

/// The terminal's current colours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Colors {
    /// Background of cells with no background of their own. Already
    /// swapped with the foreground while reverse video (DECSCNM) is on.
    pub background: Rgb,
    /// Foreground of cells with no foreground of their own.
    pub foreground: Rgb,
    /// The cursor colour, when the terminal or a program set one.
    pub cursor: Option<Rgb>,
    /// The 256-colour palette.
    pub palette: [Rgb; 256],
}

/// The shape a program asked the cursor to have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStyle {
    /// A vertical bar at the left of the cell.
    Bar,
    /// A filled block.
    Block,
    /// A line under the cell.
    Underline,
    /// An outlined block.
    BlockHollow,
}

/// Where the cursor sits in the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorPosition {
    /// Column.
    pub x: u16,
    /// Row.
    pub y: u16,
    /// The cursor is on the right half of a wide character; the character
    /// itself starts one column to the left.
    pub wide_tail: bool,
}

/// The cursor as it should be drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// `None` when the cursor is outside the viewport (scrolled away).
    pub position: Option<CursorPosition>,
    /// False when a program hid it (DECTCEM).
    pub visible: bool,
    /// True when a program asked for a blinking cursor.
    pub blinking: bool,
    /// True when the cursor is at a password prompt.
    pub password_input: bool,
    /// Its shape.
    pub style: CursorStyle,
}

/// A colour in a cell's style, before it is resolved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StyleColor {
    /// The style doesn't choose a colour; use the default.
    #[default]
    None,
    /// An index into the palette.
    Palette(u8),
    /// A direct colour.
    Rgb(Rgb),
}

impl StyleColor {
    fn from_ffi(c: ffi::GhosttyStyleColor) -> StyleColor {
        match c.tag {
            ffi::GHOSTTY_STYLE_COLOR_PALETTE => StyleColor::Palette(c.value[0]),
            ffi::GHOSTTY_STYLE_COLOR_RGB => {
                StyleColor::Rgb(Rgb::new(c.value[0], c.value[1], c.value[2]))
            }
            _ => StyleColor::None,
        }
    }

    /// The colour this resolves to with `palette`, or `None` for the default.
    pub fn resolve(self, palette: &[Rgb; 256]) -> Option<Rgb> {
        match self {
            StyleColor::None => None,
            StyleColor::Palette(i) => Some(palette[usize::from(i)]),
            StyleColor::Rgb(rgb) => Some(rgb),
        }
    }
}

/// An underline style (SGR 4 and its `4:n` sub-parameters).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Underline {
    /// Not underlined.
    #[default]
    None,
    /// One straight line.
    Single,
    /// Two straight lines.
    Double,
    /// A wavy line.
    Curly,
    /// A dotted line.
    Dotted,
    /// A dashed line.
    Dashed,
}

/// How a cell looks, apart from its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    /// Foreground as the program set it.
    pub fg: StyleColor,
    /// Background as the program set it.
    pub bg: StyleColor,
    /// Underline colour; `None` means the foreground.
    pub underline_color: StyleColor,
    /// Bold.
    pub bold: bool,
    /// Italic.
    pub italic: bool,
    /// Faint (dim).
    pub faint: bool,
    /// Blinking.
    pub blink: bool,
    /// Foreground and background swapped.
    pub inverse: bool,
    /// Hidden text.
    pub invisible: bool,
    /// Struck through.
    pub strikethrough: bool,
    /// Line above.
    pub overline: bool,
    /// Underline style.
    pub underline: Underline,
}

impl Style {
    fn from_ffi(s: &ffi::GhosttyStyle) -> Style {
        let has = |flag| s.flags & flag != 0;
        let underline = match (s.flags & ffi::GHOSTTY_STYLE_UNDERLINE_MASK)
            >> ffi::GHOSTTY_STYLE_UNDERLINE_SHIFT
        {
            ffi::GHOSTTY_SGR_UNDERLINE_SINGLE => Underline::Single,
            ffi::GHOSTTY_SGR_UNDERLINE_DOUBLE => Underline::Double,
            ffi::GHOSTTY_SGR_UNDERLINE_CURLY => Underline::Curly,
            ffi::GHOSTTY_SGR_UNDERLINE_DOTTED => Underline::Dotted,
            ffi::GHOSTTY_SGR_UNDERLINE_DASHED => Underline::Dashed,
            _ => Underline::None,
        };
        Style {
            fg: StyleColor::from_ffi(s.fg_color),
            bg: StyleColor::from_ffi(s.bg_color),
            underline_color: StyleColor::from_ffi(s.underline_color),
            bold: has(ffi::GHOSTTY_STYLE_FLAG_BOLD),
            italic: has(ffi::GHOSTTY_STYLE_FLAG_ITALIC),
            faint: has(ffi::GHOSTTY_STYLE_FLAG_FAINT),
            blink: has(ffi::GHOSTTY_STYLE_FLAG_BLINK),
            inverse: has(ffi::GHOSTTY_STYLE_FLAG_INVERSE),
            invisible: has(ffi::GHOSTTY_STYLE_FLAG_INVISIBLE),
            strikethrough: has(ffi::GHOSTTY_STYLE_FLAG_STRIKETHROUGH),
            overline: has(ffi::GHOSTTY_STYLE_FLAG_OVERLINE),
            underline,
        }
    }
}

/// How many columns a cell's character takes, by the terminal's width rules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CellWidth {
    /// One column.
    #[default]
    Narrow,
    /// Two columns: this cell and the spacer after it.
    Wide,
    /// The right half of a wide character. Draw nothing here.
    SpacerTail,
    /// Padding at the end of a line whose wide character wrapped to the
    /// next line. Draw nothing here.
    SpacerHead,
}

/// One cell of a row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// The grapheme cluster: a base character and any combining marks.
    /// Empty when the cell has no text.
    pub text: String,
    /// The cell's width.
    pub width: CellWidth,
    /// The cell's style.
    pub style: Style,
    /// The resolved foreground, or `None` for the default foreground. Bold
    /// doesn't brighten it; inverse isn't applied.
    pub fg: Option<Rgb>,
    /// The resolved background, or `None` for the default background.
    /// Inverse isn't applied.
    pub bg: Option<Rgb>,
    /// The cell is inside the selection.
    pub selected: bool,
}

/// A terminal's screen, copied for drawing.
pub struct RenderState {
    raw: NonNull<ffi::GhosttyRenderStateImpl>,
    rows: NonNull<ffi::GhosttyRenderStateRowIteratorImpl>,
    cells: NonNull<ffi::GhosttyRenderStateRowCellsImpl>,
}

// SAFETY: the handles have no thread affinity; `&mut self` on every call
// that touches them and `!Sync` keep them on one thread at a time.
unsafe impl Send for RenderState {}

impl RenderState {
    /// Creates an empty render state; call [`RenderState::update`] to fill it.
    pub fn new() -> Result<RenderState, Error> {
        let mut raw: ffi::GhosttyRenderState = std::ptr::null_mut();
        // SAFETY: the allocator is static and `raw` is a valid out pointer.
        check(unsafe { ffi::ghostty_render_state_new(rust_allocator(), &mut raw) })?;
        let raw = NonNull::new(raw).ok_or(Error::OutOfMemory)?;
        let state = PartialState { raw };

        let mut rows: ffi::GhosttyRenderStateRowIterator = std::ptr::null_mut();
        // SAFETY: as above.
        check(unsafe { ffi::ghostty_render_state_row_iterator_new(rust_allocator(), &mut rows) })?;
        let rows = NonNull::new(rows).ok_or(Error::OutOfMemory)?;

        let mut cells: ffi::GhosttyRenderStateRowCells = std::ptr::null_mut();
        // SAFETY: as above.
        let result =
            check(unsafe { ffi::ghostty_render_state_row_cells_new(rust_allocator(), &mut cells) });
        let cells = match result.and_then(|()| NonNull::new(cells).ok_or(Error::OutOfMemory)) {
            Ok(cells) => cells,
            Err(error) => {
                // SAFETY: `rows` was created above and is freed once.
                unsafe { ffi::ghostty_render_state_row_iterator_free(rows.as_ptr()) };
                return Err(error);
            }
        };
        let raw = state.into_raw();
        Ok(RenderState { raw, rows, cells })
    }

    /// Copies the terminal's current screen. Dirty state accumulates until
    /// [`RenderState::clean`]. Row and cell data read before this call are
    /// stale afterwards.
    pub fn update(&mut self, terminal: &mut Terminal) -> Result<(), Error> {
        // SAFETY: both handles are live; the terminal is borrowed mutably
        // because the update consumes its dirty flags.
        check(unsafe { ffi::ghostty_render_state_update(self.raw.as_ptr(), terminal.raw.as_ptr()) })
    }

    /// Marks the whole frame as drawn: the frame and every row become clean.
    pub fn clean(&mut self) {
        // SAFETY: the handle is live. The only failure is a NULL handle.
        unsafe { ffi::ghostty_render_state_clean(self.raw.as_ptr()) };
    }

    /// The viewport size in cells, as `(columns, rows)`.
    pub fn size(&self) -> (u16, u16) {
        let mut cols: u16 = 0;
        let mut rows: u16 = 0;
        // SAFETY: COLS and ROWS write a `u16`.
        unsafe {
            ffi::ghostty_render_state_get(
                self.raw.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_DATA_COLS,
                (&raw mut cols).cast(),
            );
            ffi::ghostty_render_state_get(
                self.raw.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_DATA_ROWS,
                (&raw mut rows).cast(),
            );
        }
        (cols, rows)
    }

    /// How much changed since the last [`RenderState::clean`].
    pub fn dirty(&self) -> Dirty {
        let mut dirty: ffi::GhosttyRenderStateDirty = ffi::GHOSTTY_RENDER_STATE_DIRTY_FULL;
        // SAFETY: DIRTY writes a `GhosttyRenderStateDirty`.
        unsafe {
            ffi::ghostty_render_state_get(
                self.raw.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_DATA_DIRTY,
                (&raw mut dirty).cast(),
            )
        };
        match dirty {
            ffi::GHOSTTY_RENDER_STATE_DIRTY_FALSE => Dirty::Clean,
            ffi::GHOSTTY_RENDER_STATE_DIRTY_PARTIAL => Dirty::Partial,
            _ => Dirty::Full,
        }
    }

    /// The default colours, cursor colour and palette.
    pub fn colors(&self) -> Colors {
        let mut raw = ffi::GhosttyRenderStateColors {
            size: size_of::<ffi::GhosttyRenderStateColors>(),
            background: Default::default(),
            foreground: Default::default(),
            cursor: Default::default(),
            cursor_has_value: false,
            palette: [Default::default(); 256],
        };
        // SAFETY: COLORS fills a sized `GhosttyRenderStateColors` whose
        // `size` field is set.
        unsafe {
            ffi::ghostty_render_state_get(
                self.raw.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_DATA_COLORS,
                (&raw mut raw).cast(),
            )
        };
        Colors {
            background: Rgb::from_ffi(raw.background),
            foreground: Rgb::from_ffi(raw.foreground),
            cursor: raw.cursor_has_value.then(|| Rgb::from_ffi(raw.cursor)),
            palette: raw.palette.map(Rgb::from_ffi),
        }
    }

    /// The cursor.
    pub fn cursor(&self) -> Cursor {
        let mut raw = ffi::GhosttyRenderStateCursor {
            size: size_of::<ffi::GhosttyRenderStateCursor>(),
            ..Default::default()
        };
        // SAFETY: CURSOR fills a sized `GhosttyRenderStateCursor` whose
        // `size` field is set.
        unsafe {
            ffi::ghostty_render_state_get(
                self.raw.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_DATA_CURSOR,
                (&raw mut raw).cast(),
            )
        };
        Cursor {
            position: raw.viewport_has_value.then_some(CursorPosition {
                x: raw.viewport_x,
                y: raw.viewport_y,
                wide_tail: raw.wide_tail,
            }),
            visible: raw.visible,
            blinking: raw.blinking,
            password_input: raw.password_input,
            style: match raw.visual_style {
                ffi::GHOSTTY_CURSOR_STYLE_BAR => CursorStyle::Bar,
                ffi::GHOSTTY_CURSOR_STYLE_UNDERLINE => CursorStyle::Underline,
                ffi::GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW => CursorStyle::BlockHollow,
                _ => CursorStyle::Block,
            },
        }
    }

    /// Starts walking the rows from the top of the viewport.
    pub fn rows(&mut self) -> Result<Rows<'_>, Error> {
        let mut rows = self.rows.as_ptr();
        // SAFETY: ROW_ITERATOR populates the pre-allocated iterator handle
        // passed by pointer; it stays valid while `self` is borrowed.
        check(unsafe {
            ffi::ghostty_render_state_get(
                self.raw.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                (&raw mut rows).cast(),
            )
        })?;
        Ok(Rows {
            state: self,
            positioned: false,
        })
    }
}

impl Drop for RenderState {
    fn drop(&mut self) {
        // SAFETY: each handle is live and freed exactly once.
        unsafe {
            ffi::ghostty_render_state_row_cells_free(self.cells.as_ptr());
            ffi::ghostty_render_state_row_iterator_free(self.rows.as_ptr());
            ffi::ghostty_render_state_free(self.raw.as_ptr());
        }
    }
}

/// Frees a render state if construction fails halfway.
struct PartialState {
    raw: NonNull<ffi::GhosttyRenderStateImpl>,
}

impl PartialState {
    fn into_raw(self) -> NonNull<ffi::GhosttyRenderStateImpl> {
        let raw = self.raw;
        std::mem::forget(self);
        raw
    }
}

impl Drop for PartialState {
    fn drop(&mut self) {
        // SAFETY: the handle is live and owned by this guard only.
        unsafe { ffi::ghostty_render_state_free(self.raw.as_ptr()) }
    }
}

/// A walk over a render state's rows, top to bottom.
///
/// Call [`Rows::next`] (every row) or [`Rows::next_dirty`] (rows to redraw)
/// to move to a row, then read it with [`Rows::cells`].
pub struct Rows<'a> {
    state: &'a mut RenderState,
    positioned: bool,
}

impl Rows<'_> {
    /// Moves to the next row and returns its viewport row index.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<u16> {
        // SAFETY: the iterator was populated by `RenderState::rows` and the
        // render state is borrowed, so it hasn't been updated since.
        let moved =
            unsafe { ffi::ghostty_render_state_row_iterator_next(self.state.rows.as_ptr()) };
        self.positioned = moved;
        if !moved {
            return None;
        }
        // Without overscan, rows are visited from viewport row 0 with no
        // gaps; read the index the library reports.
        let mut y: i32 = 0;
        // SAFETY: VIEWPORT_Y writes an `int32_t`.
        let result = unsafe {
            ffi::ghostty_render_state_row_get(
                self.state.rows.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_ROW_DATA_VIEWPORT_Y,
                (&raw mut y).cast(),
            )
        };
        if result != GHOSTTY_SUCCESS {
            return None;
        }
        u16::try_from(y).ok()
    }

    /// Moves to the next row that needs redrawing and returns its index.
    /// After a full change, that is every remaining row.
    pub fn next_dirty(&mut self) -> Option<u16> {
        let mut y: u16 = 0;
        // SAFETY: as in `next`; `y` is a valid out pointer.
        let moved = unsafe {
            ffi::ghostty_render_state_row_iterator_next_dirty(self.state.rows.as_ptr(), &mut y)
        };
        self.positioned = moved;
        moved.then_some(y)
    }

    /// Whether the current row changed since the last clean.
    pub fn is_dirty(&self) -> bool {
        if !self.positioned {
            return false;
        }
        let mut dirty = false;
        // SAFETY: ROW_DATA_DIRTY writes a `bool`; the iterator is positioned.
        unsafe {
            ffi::ghostty_render_state_row_get(
                self.state.rows.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_ROW_DATA_DIRTY,
                (&raw mut dirty).cast(),
            )
        };
        dirty
    }

    /// The selected columns of the current row, inclusive, if any.
    pub fn selection(&self) -> Option<(u16, u16)> {
        if !self.positioned {
            return None;
        }
        let mut selection = ffi::GhosttyRenderStateRowSelection {
            size: size_of::<ffi::GhosttyRenderStateRowSelection>(),
            ..Default::default()
        };
        // SAFETY: SELECTION fills a sized struct whose `size` is set.
        let result = unsafe {
            ffi::ghostty_render_state_row_get(
                self.state.rows.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION,
                (&raw mut selection).cast(),
            )
        };
        (result == GHOSTTY_SUCCESS).then_some((selection.start_x, selection.end_x))
    }

    /// Reads the current row's cells into `out`, one per column. Reuses
    /// `out`'s storage, so passing the same vector every frame avoids
    /// allocating.
    pub fn cells(&mut self, out: &mut Vec<Cell>) -> Result<(), Error> {
        if !self.positioned {
            return Err(Error::InvalidValue);
        }
        let cells = self.state.cells.as_ptr();
        let mut cells_handle = cells;
        // SAFETY: ROW_DATA_CELLS populates the pre-allocated cells handle.
        check(unsafe {
            ffi::ghostty_render_state_row_get(
                self.state.rows.as_ptr(),
                ffi::GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                (&raw mut cells_handle).cast(),
            )
        })?;
        let mut n = 0;
        let mut codepoints = [0u32; 16];
        // SAFETY: the cells handle was just populated for this row.
        while unsafe { ffi::ghostty_render_state_row_cells_next(cells) } {
            if out.len() == n {
                out.push(Cell::default());
            }
            read_cell(cells, &mut out[n], &mut codepoints)?;
            n += 1;
        }
        out.truncate(n);
        Ok(())
    }
}

fn read_cell(
    cells: ffi::GhosttyRenderStateRowCells,
    cell: &mut Cell,
    codepoints: &mut [u32; 16],
) -> Result<(), Error> {
    // Text: the base codepoint and any combining codepoints.
    cell.text.clear();
    let mut buf = ffi::GhosttyCodepointBuffer {
        ptr: codepoints.as_mut_ptr(),
        cap: codepoints.len(),
        len: 0,
    };
    // SAFETY: GRAPHEMES_BUF writes at most `cap` codepoints to `ptr`.
    let result = unsafe {
        ffi::ghostty_render_state_row_cells_get(
            cells,
            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF,
            (&raw mut buf).cast(),
        )
    };
    if result == GHOSTTY_OUT_OF_SPACE {
        let mut long = vec![0u32; buf.len];
        let mut buf = ffi::GhosttyCodepointBuffer {
            ptr: long.as_mut_ptr(),
            cap: long.len(),
            len: 0,
        };
        // SAFETY: as above, with a buffer of the reported length.
        check(unsafe {
            ffi::ghostty_render_state_row_cells_get(
                cells,
                ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF,
                (&raw mut buf).cast(),
            )
        })?;
        long.truncate(buf.len);
        cell.text
            .extend(long.iter().filter_map(|&c| char::from_u32(c)));
    } else {
        check(result)?;
        let len = buf.len.min(codepoints.len());
        cell.text
            .extend(codepoints[..len].iter().filter_map(|&c| char::from_u32(c)));
    }

    // Width, from the raw cell.
    let mut raw: ffi::GhosttyCell = 0;
    // SAFETY: RAW writes a `GhosttyCell` (u64).
    check(unsafe {
        ffi::ghostty_render_state_row_cells_get(
            cells,
            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW,
            (&raw mut raw).cast(),
        )
    })?;
    let mut wide: ffi::GhosttyCellWide = ffi::GHOSTTY_CELL_WIDE_NARROW;
    // SAFETY: WIDE writes a `GhosttyCellWide`.
    check(unsafe {
        ffi::ghostty_cell_get(raw, ffi::GHOSTTY_CELL_DATA_WIDE, (&raw mut wide).cast())
    })?;
    cell.width = match wide {
        ffi::GHOSTTY_CELL_WIDE_WIDE => CellWidth::Wide,
        ffi::GHOSTTY_CELL_WIDE_SPACER_TAIL => CellWidth::SpacerTail,
        ffi::GHOSTTY_CELL_WIDE_SPACER_HEAD => CellWidth::SpacerHead,
        _ => CellWidth::Narrow,
    };

    // Style.
    let mut style = ffi::GhosttyStyle::default();
    // SAFETY: STYLE writes a 16-byte `GhosttyStyle`.
    check(unsafe {
        ffi::ghostty_render_state_row_cells_get(
            cells,
            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
            (&raw mut style).cast(),
        )
    })?;
    cell.style = Style::from_ffi(&style);

    cell.fg = read_color(cells, ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR)?;
    cell.bg = read_color(cells, ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR)?;

    let mut selected = false;
    // SAFETY: SELECTED writes a `bool`.
    check(unsafe {
        ffi::ghostty_render_state_row_cells_get(
            cells,
            ffi::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_SELECTED,
            (&raw mut selected).cast(),
        )
    })?;
    cell.selected = selected;
    Ok(())
}

fn read_color(
    cells: ffi::GhosttyRenderStateRowCells,
    data: ffi::GhosttyRenderStateRowCellsData,
) -> Result<Option<Rgb>, Error> {
    let mut rgb = ffi::GhosttyColorRgb::default();
    // SAFETY: FG_COLOR and BG_COLOR write a `GhosttyColorRgb`.
    let result =
        unsafe { ffi::ghostty_render_state_row_cells_get(cells, data, (&raw mut rgb).cast()) };
    if result == GHOSTTY_NO_VALUE {
        return Ok(None);
    }
    check(result)?;
    Ok(Some(Rgb::from_ffi(rgb)))
}
