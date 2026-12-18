//! Themes: named sets of colours for the terminal and neno's own window
//! (GLOSSARY.md, ADR 0015). This crate draws nothing and reads no config
//! file; it holds:
//!
//! - [`Theme`]: every colour resolved. Unset terminal colours keep xterm's
//!   values, light or dark comes from the background unless a TOML Theme
//!   states it ([`Appearance::of_background`]), and [`Chrome`] colours are
//!   worked out with text at [`MINIMUM_CONTRAST`] or better.
//! - The bundled catalogue ([`bundled_themes`], [`DEFAULT_THEME`]),
//!   generated at build time from upstream files at pinned commits, each
//!   with its [`ThemeSource`] for the licence notices.
//! - The two file formats: neno's TOML ([`read_toml_theme`],
//!   [`toml_theme_schema`]) and Ghostty theme files as downloaded
//!   ([`read_ghostty_theme`]), with errors and warnings by line.
//! - The themes folder ([`read_themes_folder`], [`read_theme_file`]) and
//!   name lookup over bundled and user Themes ([`ThemeCatalogue`]).

mod catalogue;
mod chrome;
mod colours;
mod diagnostic;
mod files;
mod folder;
mod ghostty;
mod rgb;
mod theme;
mod toml_theme;
mod xterm;

pub use catalogue::{
    BundledTheme, DEFAULT_THEME, ThemeSource, bundled_theme, bundled_themes, default_theme,
    theme_sources,
};
pub use chrome::{Chrome, ChromeRole, MINIMUM_CONTRAST};
pub use diagnostic::{Diagnostic, LoadedTheme, ThemeFileError};
pub use files::read_ghostty_theme;
pub use folder::{
    ThemeCatalogue, ThemeFile, ThemeFileFailure, ThemeFormat, ThemeOrigin, ThemesFolder,
    read_theme_file, read_themes_folder, theme_file_name,
};
pub use rgb::Rgb;
pub use theme::{Appearance, Theme};
pub use toml_theme::{read_toml_theme, toml_theme_schema};
