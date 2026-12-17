//! The colours a Theme source states, before defaults are filled in.
//!
//! This file is self-contained apart from `rgb.rs`: `build.rs` includes it too.

use crate::rgb::Rgb;

/// What one Theme file or upstream source says. Anything left `None` (or
/// out of `palette`) takes its default when the Theme is built.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatedColours {
    pub background: Option<Rgb>,
    pub foreground: Option<Rgb>,
    pub cursor: Option<Rgb>,
    pub cursor_text: Option<Rgb>,
    pub selection_background: Option<Rgb>,
    /// `Some(None)`: selected text keeps its own colours.
    pub selection_foreground: Option<Option<Rgb>>,
    /// Terminal colours by index; a later entry for the same index wins.
    pub palette: Vec<(u8, Rgb)>,
}

impl StatedColours {
    pub fn set_palette(&mut self, index: u8, colour: Rgb) {
        self.palette.retain(|(i, _)| *i != index);
        self.palette.push((index, colour));
    }
}
