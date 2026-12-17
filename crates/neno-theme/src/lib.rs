//! Themes for neno.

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
    BundledTheme, DEFAULT_THEME, ThemeSource, bundled_themes, default_theme, theme_sources,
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
pub use toml_theme::read_toml_theme;
