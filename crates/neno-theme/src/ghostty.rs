//! Ghostty's theme file format, read the way Ghostty reads it.
//!
//! A theme file is a Ghostty config file: `key = value` lines, blank lines
//! and `#` comment lines. Only the colour keys matter to a Theme; any other
//! key is ignored with a warning. Ghostty's rules followed here (checked
//! against its `src/cli/args.zig` and `src/terminal/color.zig`):
//!
//! - Spaces, tabs and a trailing CR around lines, keys and values are
//!   ignored, and a value in double quotes loses the quotes.
//! - A later line for the same key wins; an empty value puts the default
//!   back (for `palette`, the whole palette).
//! - Colours are `#rgb`, `#rrggbb`, `#rrrgggbbb`, `#rrrrggggbbbb`, `rgb` or
//!   `rrggbb` without the `#`, or X11's `rgb:r/g/b` with 1 to 4 hex digits
//!   each. X11 colour names are not read.
//! - `palette = N=COLOUR` takes `N` in decimal or with a `0x`, `0o` or `0b`
//!   prefix.
//!
//! This file is self-contained apart from `rgb.rs` and `colours.rs`:
//! `build.rs` includes it too.

use crate::colours::StatedColours;
use crate::rgb::Rgb;

/// Ghostty's default background, for files that set none.
pub const DEFAULT_BACKGROUND: Rgb = Rgb::new(0x28, 0x2c, 0x34);
/// Ghostty's default foreground, for files that set none.
pub const DEFAULT_FOREGROUND: Rgb = Rgb::new(0xff, 0xff, 0xff);

/// A message about one line (1-based) of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineMessage {
    pub line: usize,
    pub message: String,
}

/// What a Ghostty theme file says.
#[derive(Clone, Debug, Default)]
pub struct GhosttyFile {
    pub colours: StatedColours,
    pub warnings: Vec<LineMessage>,
    pub errors: Vec<LineMessage>,
}

/// A colour value, which for some keys may name a colour of the cell.
enum Value {
    Unset,
    Colour(Rgb),
    CellForeground,
    CellBackground,
}

pub fn parse(contents: &str) -> GhosttyFile {
    let contents = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    let mut file = GhosttyFile::default();
    for (index, raw) in contents.split('\n').enumerate() {
        let line = index + 1;
        let entry = raw.trim_matches([' ', '\t', '\r']);
        if entry.is_empty() || entry.starts_with('#') {
            continue;
        }
        let (key, value) = match entry.split_once('=') {
            Some((key, value)) => (key.trim_matches([' ', '\t']), Some(unquote(value))),
            None => (entry, None),
        };
        file.entry(line, key, value);
    }
    // Ghostty draws selected text in the window background unless told
    // otherwise.
    if file.colours.selection_foreground.is_none() {
        let background = file.colours.background.unwrap_or(DEFAULT_BACKGROUND);
        file.colours.selection_foreground = Some(Some(background));
    }
    file
}

fn unquote(value: &str) -> &str {
    let value = value.trim_matches([' ', '\t']);
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

impl GhosttyFile {
    fn entry(&mut self, line: usize, key: &str, value: Option<&str>) {
        const COLOUR_KEYS: [&str; 7] = [
            "palette",
            "background",
            "foreground",
            "cursor-color",
            "cursor-text",
            "selection-background",
            "selection-foreground",
        ];
        if !COLOUR_KEYS.contains(&key) {
            self.warn(
                line,
                format!("`{key}` is not a Theme colour; neno ignores it"),
            );
            return;
        }
        let Some(value) = value else {
            self.error(line, format!("`{key}` needs a value: `{key} = …`"));
            return;
        };
        if key == "palette" {
            self.palette(line, value);
            return;
        }
        let Some(value) = self.value(line, value) else {
            return;
        };
        let colours = &mut self.colours;
        match (key, value) {
            ("background", Value::Unset) => colours.background = None,
            ("background", Value::Colour(c)) => colours.background = Some(c),
            ("foreground", Value::Unset) => colours.foreground = None,
            ("foreground", Value::Colour(c)) => colours.foreground = Some(c),
            ("cursor-color", Value::Unset) => colours.cursor = None,
            ("cursor-color", Value::Colour(c)) => colours.cursor = Some(c),
            // neno draws text under the cursor in the cell's background when
            // the Theme sets no colour for it.
            ("cursor-text", Value::Unset | Value::CellBackground) => colours.cursor_text = None,
            ("cursor-text", Value::Colour(c)) => colours.cursor_text = Some(c),
            ("selection-background", Value::Unset) => colours.selection_background = None,
            ("selection-background", Value::Colour(c)) => colours.selection_background = Some(c),
            ("selection-foreground", Value::Unset) => colours.selection_foreground = None,
            ("selection-foreground", Value::Colour(c)) => {
                colours.selection_foreground = Some(Some(c))
            }
            ("selection-foreground", Value::CellForeground) => {
                colours.selection_foreground = Some(None)
            }
            (_, Value::CellForeground) => {
                self.unsupported_cell_colour(line, key, "cell-foreground")
            }
            (_, Value::CellBackground) => {
                self.unsupported_cell_colour(line, key, "cell-background")
            }
            _ => unreachable!("every colour key is matched above"),
        }
    }

    fn value(&mut self, line: usize, text: &str) -> Option<Value> {
        let text = text.trim_matches([' ', '\t']);
        match text {
            "" => Some(Value::Unset),
            "cell-foreground" => Some(Value::CellForeground),
            "cell-background" => Some(Value::CellBackground),
            _ => self.colour(line, text).map(Value::Colour),
        }
    }

    fn palette(&mut self, line: usize, value: &str) {
        if value.trim().is_empty() {
            self.colours.palette.clear();
            return;
        }
        let Some((index, colour)) = value.split_once('=') else {
            self.error(
                line,
                format!("`palette = {value}` must look like `palette = 3=#e0af68`"),
            );
            return;
        };
        let Some(index) = parse_index(index.trim_matches([' ', '\t'])) else {
            self.error(
                line,
                format!(
                    "`{}` is not a terminal colour index; use 0 to 255",
                    index.trim()
                ),
            );
            return;
        };
        if let Some(colour) = self.colour(line, colour.trim_matches([' ', '\t'])) {
            self.colours.set_palette(index, colour);
        }
    }

    fn colour(&mut self, line: usize, text: &str) -> Option<Rgb> {
        let colour = parse_colour(text);
        if colour.is_none() {
            let looks_like_a_name =
                text.starts_with(|c: char| c.is_ascii_alphabetic()) && !text.starts_with("rgb");
            let message = if looks_like_a_name {
                format!(
                    "neno doesn't read colour names like `{text}`; use a hex colour like #1a1b26"
                )
            } else {
                format!("`{text}` is not a colour; use a hex colour like #1a1b26")
            };
            self.error(line, message);
        }
        colour
    }

    fn unsupported_cell_colour(&mut self, line: usize, key: &str, value: &str) {
        self.warn(
            line,
            format!("neno can't use `{value}` for `{key}`; this line is ignored"),
        );
    }

    fn warn(&mut self, line: usize, message: String) {
        self.warnings.push(LineMessage { line, message });
    }

    fn error(&mut self, line: usize, message: String) {
        self.errors.push(LineMessage { line, message });
    }
}

/// A palette index the way Zig's `parseInt(u8, text, 0)` reads it.
fn parse_index(text: &str) -> Option<u8> {
    let (digits, radix) = match text.get(..2) {
        Some("0x" | "0X") => (&text[2..], 16),
        Some("0o" | "0O") => (&text[2..], 8),
        Some("0b" | "0B") => (&text[2..], 2),
        _ => (text, 10),
    };
    let digits = digits.replace('_', "");
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    u8::from_str_radix(&digits, radix).ok()
}

/// A colour the way Ghostty's `RGB.parse` reads it, minus X11 names.
pub fn parse_colour(text: &str) -> Option<Rgb> {
    let text = text.trim_matches([' ', '\t']);
    // Hex digits are ASCII; anything else would be sliced mid-character.
    if !text.is_ascii() {
        return None;
    }
    if let Some(hex) = text.strip_prefix('#') {
        let width = match hex.len() {
            3 => 1,
            6 => 2,
            9 => 3,
            12 => 4,
            _ => return None,
        };
        return Some(Rgb::new(
            scaled(&hex[..width])?,
            scaled(&hex[width..2 * width])?,
            scaled(&hex[2 * width..])?,
        ));
    }
    if text.len() == 3 || text.len() == 6 {
        let width = text.len() / 3;
        if let (Some(r), Some(g), Some(b)) = (
            scaled(&text[..width]),
            scaled(&text[width..2 * width]),
            scaled(&text[2 * width..]),
        ) {
            return Some(Rgb::new(r, g, b));
        }
    }
    let channels = text.strip_prefix("rgb:")?;
    let mut parts = channels.split('/');
    let colour = Rgb::new(
        scaled(parts.next()?)?,
        scaled(parts.next()?)?,
        scaled(parts.next()?)?,
    );
    parts.next().is_none().then_some(colour)
}

/// 1 to 4 hex digits scaled to 8 bits, rounding down like Ghostty.
fn scaled(digits: &str) -> Option<u8> {
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    let max = (1u32 << (4 * digits.len())) - 1;
    u8::try_from(value * 255 / max).ok()
}
