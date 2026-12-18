//! neno's own Theme format: a TOML file in the themes folder.

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::chrome::{ChromeRole, MINIMUM_CONTRAST, StatedChrome};
use crate::colours::StatedColours;
use crate::diagnostic::{Diagnostic, LoadedTheme, ThemeFileError};
use crate::rgb::Rgb;
use crate::theme::{Appearance, Theme};

/// The JSON Schema (draft 2020-12) of neno's TOML Theme format, for
/// `neno config schema`.
pub fn toml_theme_schema() -> &'static str {
    include_str!("theme.schema.json")
}

/// Reads a neno TOML Theme. `name` is the Theme's name: for a file in the
/// themes folder, the file name without `.toml`.
pub fn read_toml_theme(name: &str, contents: &str) -> Result<LoadedTheme, ThemeFileError> {
    let document = DeTable::parse(contents).map_err(|error| ThemeFileError {
        errors: vec![syntax_error(contents, &error)],
    })?;
    let mut reader = Reader {
        text: contents,
        stated: StatedColours::default(),
        appearance: None,
        chrome: StatedChrome::default(),
        chrome_offsets: Vec::new(),
        errors: Vec::new(),
    };
    let document = document.get_ref();
    reader.top_level(document);
    for key in ["background", "foreground"] {
        if !document.contains_key(key) {
            reader.missing(key);
        }
    }
    if !reader.errors.is_empty() {
        let mut errors = reader.errors;
        // In file order, with problems that have no line last.
        errors.sort_by_key(|e| e.line.unwrap_or(usize::MAX));
        return Err(ThemeFileError { errors });
    }
    let theme = Theme::resolve(name, &reader.stated, reader.appearance, &reader.chrome);
    let mut warnings = Vec::new();
    for (text, background) in ChromeRole::TEXT_ON_BACKGROUND {
        let Some(&(_, offset)) = reader.chrome_offsets.iter().find(|(r, _)| *r == text) else {
            continue;
        };
        let ratio = theme
            .chrome()
            .get(text)
            .contrast_ratio(theme.chrome().get(background));
        if ratio < MINIMUM_CONTRAST {
            warnings.push(Diagnostic::at_offset(
                contents,
                offset,
                format!(
                    "`{}` has {ratio:.1}:1 contrast against `{}`; \
                     text needs at least {MINIMUM_CONTRAST}:1 to stay readable",
                    text.key(),
                    background.key()
                ),
            ));
        }
    }
    warnings.sort_by_key(|w| w.line);
    Ok(LoadedTheme { theme, warnings })
}

fn syntax_error(contents: &str, error: &toml::de::Error) -> Diagnostic {
    let message = error.message().trim_end().to_owned();
    match error.span() {
        Some(span) => Diagnostic::at_offset(contents, span.start, message),
        None => Diagnostic {
            line: None,
            message,
        },
    }
}

const TOP_LEVEL_KEYS: &[&str] = &[
    "background",
    "foreground",
    "cursor",
    "cursor-text",
    "selection-background",
    "selection-foreground",
    "appearance",
    "palette",
    "chrome",
];

/// A known key the user probably meant: the same key spelled with `_`, or
/// the neno name of a Ghostty key.
fn suggestion(name: &str, known: &[&str]) -> Option<String> {
    let dashed = name.to_ascii_lowercase().replace('_', "-");
    let neno = match dashed.as_str() {
        "cursor-color" => "cursor",
        other => other,
    };
    known.contains(&neno).then(|| neno.to_owned())
}

struct Reader<'a> {
    text: &'a str,
    stated: StatedColours,
    appearance: Option<Appearance>,
    chrome: StatedChrome,
    /// Where each stated chrome colour is, for contrast warnings.
    chrome_offsets: Vec<(ChromeRole, usize)>,
    errors: Vec<Diagnostic>,
}

type Entry<'t, 'i> = (
    &'t Spanned<std::borrow::Cow<'i, str>>,
    &'t Spanned<DeValue<'i>>,
);

impl Reader<'_> {
    fn top_level(&mut self, table: &DeTable<'_>) {
        for (key, value) in table.iter() {
            let entry = (key, value);
            match key.get_ref().as_ref() {
                "background" => self.stated.background = self.colour(entry),
                "foreground" => self.stated.foreground = self.colour(entry),
                "cursor" => self.stated.cursor = self.colour(entry),
                "cursor-text" => self.stated.cursor_text = self.colour(entry),
                "selection-background" => self.stated.selection_background = self.colour(entry),
                "selection-foreground" => {
                    self.stated.selection_foreground = self.colour(entry).map(Some)
                }
                "appearance" => self.appearance = self.appearance(entry),
                "palette" => {
                    if let Some(table) = self.table(entry) {
                        self.palette(table);
                    }
                }
                "chrome" => {
                    if let Some(table) = self.table(entry) {
                        self.chrome(table);
                    }
                }
                other => self.unknown_key(key, other, "", TOP_LEVEL_KEYS),
            }
        }
    }

    fn palette(&mut self, table: &DeTable<'_>) {
        for (key, value) in table.iter() {
            let Some(index) = key
                .get_ref()
                .parse::<u8>()
                .ok()
                .filter(|_| key.get_ref().bytes().all(|b| b.is_ascii_digit()))
            else {
                self.error_at(
                    key.span().start,
                    format!(
                        "`{}` is not a terminal colour index; use 0 to 255",
                        key.get_ref()
                    ),
                );
                continue;
            };
            if let Some(colour) = self.colour((key, value)) {
                self.stated.set_palette(index, colour);
            }
        }
    }

    fn chrome(&mut self, table: &DeTable<'_>) {
        let known: Vec<&str> = ChromeRole::ALL.iter().map(|r| r.key()).collect();
        for (key, value) in table.iter() {
            let Some(role) = ChromeRole::from_key(key.get_ref()) else {
                self.unknown_key(key, key.get_ref(), "chrome", &known);
                continue;
            };
            if let Some(colour) = self.colour((key, value)) {
                self.chrome.set(role, colour);
                self.chrome_offsets.push((role, key.span().start));
            }
        }
    }

    fn colour(&mut self, (key, value): Entry<'_, '_>) -> Option<Rgb> {
        let Some(text) = value.get_ref().as_str() else {
            self.error_at(
                value.span().start,
                format!(
                    "`{}` must be a colour string like \"#1a1b26\", not {}",
                    key.get_ref(),
                    value.get_ref().type_str()
                ),
            );
            return None;
        };
        let colour = Rgb::from_hex(text);
        if colour.is_none() {
            self.error_at(
                value.span().start,
                format!(
                    "`{}` must be a colour like \"#1a1b26\", not \"{text}\"",
                    key.get_ref()
                ),
            );
        }
        colour
    }

    fn appearance(&mut self, (key, value): Entry<'_, '_>) -> Option<Appearance> {
        match value.get_ref().as_str() {
            Some("light") => Some(Appearance::Light),
            Some("dark") => Some(Appearance::Dark),
            _ => {
                self.error_at(
                    value.span().start,
                    format!("`{}` must be \"light\" or \"dark\"", key.get_ref()),
                );
                None
            }
        }
    }

    fn table<'t, 'i>(&mut self, (key, value): Entry<'t, 'i>) -> Option<&'t DeTable<'i>> {
        let table = value.get_ref().as_table();
        if table.is_none() {
            self.error_at(
                value.span().start,
                format!("`{}` must be a table", key.get_ref()),
            );
        }
        table
    }

    fn unknown_key(
        &mut self,
        key: &Spanned<std::borrow::Cow<'_, str>>,
        name: &str,
        table: &str,
        known: &[&str],
    ) {
        let place = if table.is_empty() {
            String::new()
        } else {
            format!(" in [{table}]")
        };
        let hint = suggestion(name, known)
            .map(|s| format!("; did you mean `{s}`?"))
            .unwrap_or_default();
        self.error_at(
            key.span().start,
            format!("unknown key `{name}`{place}{hint}"),
        );
    }

    fn missing(&mut self, key: &str) {
        self.errors.push(Diagnostic {
            line: None,
            message: format!("missing `{key}`: a Theme needs a background and a foreground"),
        });
    }

    fn error_at(&mut self, offset: usize, message: String) {
        self.errors
            .push(Diagnostic::at_offset(self.text, offset, message));
    }
}
