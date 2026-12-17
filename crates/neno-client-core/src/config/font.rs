//! The terminal font in the config file: `[font]`.

use super::context::CheckContext;
use super::diagnostic::Severity;
use super::file::FontEntry;
use super::parse::{Part, Problems, Segment};

/// The family of the font built into neno (neno-render's
/// `EMBEDDED_FAMILY`), which neno uses when the configured one is missing.
const EMBEDDED_FAMILY: &str = "JetBrainsMono Nerd Font Mono";

/// The terminal font from the config file's `[font]` table. `None` leaves
/// a setting at neno's default: the embedded JetBrainsMono Nerd Font Mono,
/// at 12 points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Font {
    /// The font family, as written (matched without regard to case).
    pub family: Option<String>,
    /// The size in points, from 4 to 144.
    pub size: Option<f32>,
}

// Sizes are always finite numbers (checked when read), so `==` is an
// equivalence.
impl Eq for Font {}

/// The `[font]` table, checked. A family with an error is left out; one
/// that isn't installed (if `context` knows) is a warning.
pub(super) fn font(
    entry: FontEntry,
    context: &CheckContext,
    problems: &mut Problems<'_, '_>,
) -> Font {
    let path = [Segment::Key("font".into()), Segment::Key("family".into())];
    let family = entry.family.filter(|family| {
        if let Some(problem) = family_problem(family) {
            problems.error(&path, Part::Value, problem);
            return false;
        }
        if context.has_font_family(family) == Some(false) {
            problems.add(
                Severity::Warning,
                &path,
                Part::Value,
                format!(
                    "no font family {family:?} is installed, so neno uses its own font, \
                     {EMBEDDED_FAMILY} (`neno config fonts` lists the families it finds)"
                ),
            );
        }
        true
    });
    Font {
        family,
        size: entry.size.map(|size| size.0),
    }
}

fn family_problem(family: &str) -> Option<&'static str> {
    if family.trim().is_empty() {
        Some("the font family is empty: leave `family` out for neno's own font")
    } else if family.chars().any(char::is_control) {
        Some("a font family can't contain control characters")
    } else if family.trim() != family {
        Some("a font family can't start or end with a space")
    } else {
        None
    }
}
