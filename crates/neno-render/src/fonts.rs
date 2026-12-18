//! Fonts: the embedded Nerd Font, plus the user's fonts found without the
//! fontconfig library.

use std::path::Path;

use cosmic_text::{FontSystem, fontdb};

/// The family name of the embedded font.
pub const EMBEDDED_FAMILY: &str = "JetBrainsMono Nerd Font Mono";

/// The embedded faces: JetBrainsMono Nerd Font Mono from Nerd Fonts v3.5.1
/// (licence audit: `licenses/jetbrains-mono-nerd-font/`).
static EMBEDDED_FACES: [&[u8]; 4] = [
    include_bytes!("../fonts/JetBrainsMonoNerdFontMono-Regular.ttf"),
    include_bytes!("../fonts/JetBrainsMonoNerdFontMono-Bold.ttf"),
    include_bytes!("../fonts/JetBrainsMonoNerdFontMono-Italic.ttf"),
    include_bytes!("../fonts/JetBrainsMonoNerdFontMono-BoldItalic.ttf"),
];

/// The font settings: family and size.
#[derive(Clone, Debug, PartialEq)]
pub struct FontSettings {
    /// A font family name, such as `"DejaVu Sans Mono"`. `None` uses the
    /// embedded JetBrainsMono Nerd Font Mono.
    pub family: Option<String>,
    /// The size in points (1/72 inch at 96 dpi and scale 1, so 12 pt is
    /// 16 px). Multiplied by the display's scale factor.
    pub size: f32,
}

impl Default for FontSettings {
    fn default() -> FontSettings {
        FontSettings {
            family: None,
            size: 12.0,
        }
    }
}

/// Why a font setting can't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontError {
    /// No loaded font has this family name.
    UnknownFamily(String),
    /// The size isn't a positive number.
    InvalidSize,
}

impl std::fmt::Display for FontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FontError::UnknownFamily(name) => write!(f, "no font family named {name:?}"),
            FontError::InvalidSize => write!(f, "the font size must be a positive number"),
        }
    }
}

impl std::error::Error for FontError {}

/// The set of fonts a renderer can use.
pub struct Fonts {
    pub(crate) system: FontSystem,
}

impl Fonts {
    /// Only the embedded font. Frames drawn with these fonts are the same
    /// on every machine, which golden images rely on.
    pub fn embedded() -> Fonts {
        let mut db = fontdb::Database::new();
        load_embedded(&mut db);
        Fonts::from_db(db)
    }

    /// The embedded font plus every font installed on this machine: the
    /// directories that `fonts.conf` lists (read by a pure-Rust parser, so
    /// the fontconfig library is never loaded), or the usual font
    /// directories (`/usr/share/fonts`, `~/.local/share/fonts`, ...) when
    /// there is no `fonts.conf`. Big font collections take a while to
    /// scan, so do this off the UI thread at startup.
    pub fn with_system_fonts() -> Fonts {
        let mut db = fontdb::Database::new();
        load_embedded(&mut db);
        db.load_system_fonts();
        Fonts::from_db(db)
    }

    /// No fonts at all; add some with [`Fonts::load_fonts_dir`].
    pub fn empty() -> Fonts {
        Fonts::from_db(fontdb::Database::new())
    }

    /// Adds every font file found under `dir`, recursively.
    pub fn load_fonts_dir(&mut self, dir: &Path) {
        self.system.db_mut().load_fonts_dir(dir);
    }

    /// Whether a font with this family name is loaded (case-insensitive).
    pub fn has_family(&self, name: &str) -> bool {
        self.system.db().faces().any(|face| {
            face.families
                .iter()
                .any(|(f, _)| f.eq_ignore_ascii_case(name))
        })
    }

    /// What these fonts can draw of `font`: `font` itself, or with the
    /// embedded family in place of a family that isn't loaded and the
    /// default size in place of one that isn't a positive number, and why
    /// (the family, if both were replaced). Every set of fonts but
    /// [`Fonts::empty`] has the embedded family.
    pub fn usable(&self, font: &FontSettings) -> (FontSettings, Option<FontError>) {
        let mut usable = font.clone();
        let mut error = None;
        if !(font.size.is_finite() && font.size > 0.0) {
            usable.size = FontSettings::default().size;
            error = Some(FontError::InvalidSize);
        }
        if let Some(family) = font.family.as_deref()
            && !self.has_family(family)
        {
            usable.family = None;
            error = Some(FontError::UnknownFamily(family.to_owned()));
        }
        (usable, error)
    }

    /// The family names of every loaded font, sorted, without duplicates.
    pub fn families(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .system
            .db()
            .faces()
            .flat_map(|face| face.families.iter().map(|(f, _)| f.clone()))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// The exact family name as loaded, for a case-insensitive `name`.
    pub(crate) fn canonical_family(&self, name: &str) -> Option<String> {
        self.system.db().faces().find_map(|face| {
            face.families
                .iter()
                .find(|(f, _)| f.eq_ignore_ascii_case(name))
                .map(|(f, _)| f.clone())
        })
    }

    fn from_db(mut db: fontdb::Database) -> Fonts {
        db.set_monospace_family(EMBEDDED_FAMILY);
        // A fixed locale keeps font fallback the same on every machine.
        Fonts {
            system: FontSystem::new_with_locale_and_db("en-US".to_owned(), db),
        }
    }
}

fn load_embedded(db: &mut fontdb::Database) {
    for face in EMBEDDED_FACES {
        db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(face)));
    }
}
