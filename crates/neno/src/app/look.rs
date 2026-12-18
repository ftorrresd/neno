//! How windows look: the Theme and the font.

use neno_client_core::config::{self, Config};
use neno_proto::PresentationFacts;
use neno_render::{CellSize, FontSettings};
use neno_theme::{Appearance, Theme, ThemeCatalogue};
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
    /// and `[font]`, defaults for what it leaves out. `themes` are the
    /// Themes by name, bundled and from the themes folder
    /// ([`LiveConfig::themes`](neno_client_core::config::LiveConfig::themes)).
    pub fn from_config(config: &Config, themes: &ThemeCatalogue) -> Look {
        Look::with_theme(config, themes, config.theme_name())
    }

    /// The Look of `host`'s window: [`Look::from_config`] with the Host's
    /// own Theme, if its entry names one.
    pub fn for_host(config: &Config, themes: &ThemeCatalogue, host: &str) -> Look {
        Look::with_theme(config, themes, config.theme_name_for(host))
    }

    fn with_theme(config: &Config, themes: &ThemeCatalogue, theme: &str) -> Look {
        // The file was checked: its Themes exist, unless one is a Theme
        // file that has never been good (which is reported).
        let theme = themes
            .get(theme)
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
        theme_colors(&self.theme)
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

/// `theme`'s colours as a terminal's defaults ([`Look::default_colors`]).
pub(super) fn theme_colors(theme: &Theme) -> DefaultColors {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn look(theme: &str) -> Look {
        Look {
            theme: neno_theme::read_toml_theme("Test", theme).unwrap().theme,
            ..Look::default()
        }
    }

    fn appearance(look: &Look) -> neno_proto::Appearance {
        look.presentation(CellSize {
            width: 8,
            height: 16,
        })
        .appearance()
    }

    #[test]
    fn programs_learn_the_light_or_dark_value_the_theme_states() {
        let stated =
            look("background = \"#1a1b26\"\nforeground = \"#c0caf5\"\nappearance = \"light\"\n");
        assert_eq!(appearance(&stated), neno_proto::Appearance::Light);
    }

    #[test]
    fn otherwise_programs_learn_it_from_the_background() {
        let dark = look("background = \"#1a1b26\"\nforeground = \"#c0caf5\"\n");
        assert_eq!(appearance(&dark), neno_proto::Appearance::Dark);
        let light = look("background = \"#eff1f5\"\nforeground = \"#4c4f69\"\n");
        assert_eq!(appearance(&light), neno_proto::Appearance::Light);
    }

    #[test]
    fn the_facts_carry_the_theme_colours() {
        let look = look(
            "background = \"#102030\"\nforeground = \"#405060\"\ncursor = \"#708090\"\n\
             [palette]\n1 = \"#a0b0c0\"\n",
        );
        let facts = look.presentation(CellSize {
            width: 9,
            height: 18,
        });
        assert_eq!(facts.background, 0x102030);
        assert_eq!(facts.foreground, 0x405060);
        assert_eq!(facts.cursor, 0x708090);
        assert_eq!(facts.palette.len(), 256);
        assert_eq!(facts.palette[1], 0xa0b0c0);
        assert_eq!((facts.cell_width, facts.cell_height), (9, 18));
    }
}
