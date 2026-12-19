//! Terminal settings a Client's replica needs for drawing: the grid size
//! (with the cell size in pixels) and the default colours; and the title
//! its Tab shows.

use crate::ffi_render as ffi;
use crate::{Error, Rgb, Terminal, check};

/// The colours a terminal uses where a program hasn't chosen any. They come
/// from the Theme; programs can still change them (OSC 10/11/12/4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultColors {
    /// Default text colour.
    pub foreground: Rgb,
    /// Default background colour.
    pub background: Rgb,
    /// Cursor colour, or `None` to draw the cursor in the foreground colour.
    pub cursor: Option<Rgb>,
    /// The 256-colour palette, or `None` for libghostty-vt's built-in one.
    pub palette: Option<[Rgb; 256]>,
}

impl Terminal {
    /// Like [`Terminal::resize`], with cells of `cell_width_px` ×
    /// `cell_height_px` pixels, which programs that ask get (a Client's
    /// replica knows its font metrics).
    pub fn resize_with_cell_size(
        &mut self,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> Result<(), Error> {
        crate::check_size(cols, rows)?;
        self.resize_with_parked_viewport_pin(|terminal| {
            // SAFETY: the handle is live.
            check(unsafe {
                crate::ffi::ghostty_terminal_resize(
                    terminal.raw.as_ptr(),
                    cols,
                    rows,
                    cell_width_px,
                    cell_height_px,
                )
            })
        })
    }

    /// The title a program set (OSC 0 or 2), if any: what an unnamed
    /// Session's Tab shows. Invalid UTF-8 is replaced.
    pub fn title(&self) -> Option<String> {
        let title = self.get_string(crate::ffi::GHOSTTY_TERMINAL_DATA_TITLE)?;
        (!title.is_empty()).then(|| String::from_utf8_lossy(&title).into_owned())
    }

    /// Sets the default colours.
    pub fn set_default_colors(&mut self, colors: &DefaultColors) -> Result<(), Error> {
        let foreground = colors.foreground.to_ffi();
        let background = colors.background.to_ffi();
        let cursor = colors.cursor.map(Rgb::to_ffi);
        let palette = colors.palette.map(|p| p.map(Rgb::to_ffi));
        // SAFETY: each value points at the documented type (a
        // `GhosttyColorRgb`, or an array of 256 of them) or is NULL to
        // restore the default; the library copies it before returning.
        unsafe {
            check(crate::ffi::ghostty_terminal_set(
                self.raw.as_ptr(),
                ffi::GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND,
                (&raw const foreground).cast(),
            ))?;
            check(crate::ffi::ghostty_terminal_set(
                self.raw.as_ptr(),
                ffi::GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND,
                (&raw const background).cast(),
            ))?;
            check(crate::ffi::ghostty_terminal_set(
                self.raw.as_ptr(),
                ffi::GHOSTTY_TERMINAL_OPT_COLOR_CURSOR,
                cursor
                    .as_ref()
                    .map_or(std::ptr::null(), |c| std::ptr::from_ref(c).cast()),
            ))?;
            check(crate::ffi::ghostty_terminal_set(
                self.raw.as_ptr(),
                ffi::GHOSTTY_TERMINAL_OPT_COLOR_PALETTE,
                palette
                    .as_ref()
                    .map_or(std::ptr::null(), |p| std::ptr::from_ref(p).cast()),
            ))?;
        }
        Ok(())
    }
}
