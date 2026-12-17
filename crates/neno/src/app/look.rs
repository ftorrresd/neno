//! How windows look: the Theme and the font.

use neno_client_core::config::{self, Config};
use neno_proto::PresentationFacts;
use neno_render::{CellSize, FontSettings};
use neno_theme::{Appearance, Theme};
use neno_vt::{DefaultColors, Rgb};

/// A window's Theme, font settings and bold brightening. The default is
/// the default Theme (Tokyo Night), the embedded font at 12 pt, and bold
/// text in its own colour; [`Look::from_config`] takes them from the config
/// file.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// The Theme.
    pub theme: Theme,
    /// The terminal font.
    pub font: FontSettings,
    /// Bold text in colours 0–7 is drawn in colours 8–15.
    pub bold_is_bright: bool,
}

impl Default for Look {
    fn default() -> Look {
        Look {
            theme: neno_theme::default_theme().clone(),
            font: FontSettings::default(),
            bold_is_bright: false,
        }
    }
}

impl Look {
    /// The Look the config file asks for: its `theme`, `bold-is-bright`
    /// and `[font]`, defaults for what it leaves out.
    pub fn from_config(config: &Config) -> Look {
        // The file was checked: its Theme exists.
        let theme = neno_theme::bundled_theme(config.theme_name())
            .unwrap_or_else(|| neno_theme::default_theme());
        Look {
            theme: theme.clone(),
            font: font_settings(&config.font),
            bold_is_bright: config.bold_is_bright,
        }
    }

    /// The Theme's colours as a terminal's defaults: a replica's, so that
    /// colours programs set still show on top.
    pub fn default_colors(&self) -> DefaultColors {
        let theme = &self.theme;
        let mut palette = [Rgb::new(0, 0, 0); 256];
        for (slot, colour) in palette.iter_mut().zip(theme.palette()) {
            *slot = rgb(*colour);
        }
        DefaultColors {
            foreground: rgb(theme.foreground()),
            background: rgb(theme.background()),
            cursor: Some(rgb(theme.cursor())),
            palette: Some(palette),
        }
    }

    /// What programs in the Session learn when they ask the terminal: the
    /// Theme's colours, light or dark, and the cell size in pixels.
    pub fn presentation(&self, cell: CellSize) -> PresentationFacts {
        let theme = &self.theme;
        PresentationFacts {
            background: packed(theme.background()),
            foreground: packed(theme.foreground()),
            cursor: packed(theme.cursor()),
            palette: theme.palette().iter().map(|c| packed(*c)).collect(),
            cell_width: cell.width.max(1),
            cell_height: cell.height.max(1),
            appearance: match theme.appearance() {
                Appearance::Light => neno_proto::Appearance::Light,
                Appearance::Dark => neno_proto::Appearance::Dark,
            } as i32,
        }
    }
}

/// The renderer's settings for the config file's `[font]`.
fn font_settings(font: &config::Font) -> FontSettings {
    let default = FontSettings::default();
    FontSettings {
        family: font.family.clone(),
        size: font.size.unwrap_or(default.size),
    }
}

fn rgb(colour: neno_theme::Rgb) -> Rgb {
    Rgb::new(colour.r, colour.g, colour.b)
}

/// `0xRRGGBB`.
fn packed(colour: neno_theme::Rgb) -> u32 {
    u32::from(colour.r) << 16 | u32::from(colour.g) << 8 | u32::from(colour.b)
}
