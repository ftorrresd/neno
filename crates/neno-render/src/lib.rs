//! The Client's CPU renderer (spec: "Rendering"; ADR 0007).
//!
//! [`TerminalRenderer::render`] draws a frame from the window's
//! [`UiState`] and a libghostty-vt [`neno_vt::RenderState`] into a
//! [`Frame`] of `0x00RRGGBB` pixels, ready for softbuffer. Text is shaped
//! with cosmic-text (harfrust) and rasterised with swash; box drawing,
//! blocks, braille and Powerline separators are drawn from geometry so
//! they join across cells. The embedded font is JetBrainsMono Nerd Font
//! Mono; [`Fonts::with_system_fonts`] adds the user's fonts without the
//! fontconfig library.
//!
//! Only rows that changed are redrawn, and the returned [`Damage`] says
//! which pixels to present. [`golden`] compares frames with PNG golden
//! images, without a display server.

mod fonts;
mod frame;
mod glyphs;
pub mod golden;
mod preedit;
mod renderer;
mod sprites;
pub mod ui;

pub use fonts::{EMBEDDED_FAMILY, FontError, FontSettings, Fonts};
pub use frame::{Frame, Rect};
pub use preedit::Preedit;
pub use renderer::{CellSize, Damage, GridSize, TerminalRenderer, UiState};
