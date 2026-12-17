//! Problems found while reading a Theme file.

use std::fmt;

use crate::theme::Theme;

/// One problem in a Theme file, with the 1-based line it is on when there
/// is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: Option<usize>,
    pub message: String,
}

impl Diagnostic {
    pub(crate) fn at_line(line: usize, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            line: Some(line),
            message: message.into(),
        }
    }

    pub(crate) fn at_offset(text: &str, offset: usize, message: impl Into<String>) -> Diagnostic {
        Diagnostic::at_line(line_of(text, offset), message)
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "line {line}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

/// The 1-based line holding byte `offset` of `text`.
pub(crate) fn line_of(text: &str, offset: usize) -> usize {
    let end = offset.min(text.len());
    1 + text.as_bytes()[..end]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
}

/// A Theme file that was read, with anything worth a warning.
#[derive(Clone, Debug)]
pub struct LoadedTheme {
    pub theme: Theme,
    pub warnings: Vec<Diagnostic>,
}

/// A Theme file that could not be read. It holds every error found, in
/// file order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeFileError {
    pub errors: Vec<Diagnostic>,
}

impl fmt::Display for ThemeFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, error) in self.errors.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ThemeFileError {}
