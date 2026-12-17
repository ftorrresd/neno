//! Reading Theme files.

use crate::chrome::StatedChrome;
use crate::diagnostic::{Diagnostic, LoadedTheme, ThemeFileError};
use crate::ghostty::{self, LineMessage};
use crate::theme::Theme;

/// Reads a Ghostty theme file exactly as downloaded. `name` is the Theme's
/// name: for a file in the themes folder, the whole file name.
///
/// Light or dark always comes from the background, and chrome colours are
/// always worked out. Keys other than Theme colours are ignored with a
/// warning.
pub fn read_ghostty_theme(name: &str, contents: &str) -> Result<LoadedTheme, ThemeFileError> {
    let file = ghostty::parse(contents);
    if !file.errors.is_empty() {
        return Err(ThemeFileError {
            errors: diagnostics(file.errors),
        });
    }
    Ok(LoadedTheme {
        theme: Theme::resolve(name, &file.colours, None, &StatedChrome::default()),
        warnings: diagnostics(file.warnings),
    })
}

fn diagnostics(messages: Vec<LineMessage>) -> Vec<Diagnostic> {
    messages
        .into_iter()
        .map(|m| Diagnostic::at_line(m.line, m.message))
        .collect()
}
