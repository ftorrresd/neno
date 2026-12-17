//! A Theme with every colour resolved.

use crate::chrome::{self, Chrome, ChromeSource, StatedChrome};
use crate::colours::StatedColours;
use crate::ghostty;
use crate::rgb::Rgb;
use crate::xterm;

/// Whether a Theme is light or dark: the answer programs get when they ask
/// (`CSI ? 996 n`, ADR 0006).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    /// Light when the background's brightness is above 0.5, dark otherwise:
    /// the rule Ghostty uses to sort themes into light and dark
    /// (Rec. 709 weights on the stored sRGB channels, see [`Rgb::brightness`]).
    pub fn of_background(background: Rgb) -> Appearance {
        if background.brightness() > 0.5 {
            Appearance::Light
        } else {
            Appearance::Dark
        }
    }
}

/// A named set of colours for the terminal and neno's own window.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    name: String,
    background: Rgb,
    foreground: Rgb,
    cursor: Rgb,
    cursor_text: Option<Rgb>,
    selection_background: Rgb,
    selection_foreground: Option<Rgb>,
    palette: [Rgb; 256],
    appearance: Appearance,
    chrome: Chrome,
}

impl Theme {
    /// Fills in every default the sources leave open.
    pub(crate) fn resolve(
        name: &str,
        stated: &StatedColours,
        stated_appearance: Option<Appearance>,
        stated_chrome: &StatedChrome,
    ) -> Theme {
        let background = stated.background.unwrap_or(ghostty::DEFAULT_BACKGROUND);
        let foreground = stated.foreground.unwrap_or(ghostty::DEFAULT_FOREGROUND);
        let mut palette = xterm::PALETTE;
        for &(index, colour) in &stated.palette {
            palette[usize::from(index)] = colour;
        }
        // Without selection colours, selection shows the default colours
        // swapped, like reverse video. With only a background, selected text
        // keeps its own colours.
        let (selection_background, selection_foreground) =
            match (stated.selection_background, stated.selection_foreground) {
                (Some(bg), fg) => (bg, fg.flatten()),
                (None, Some(fg)) => (foreground, fg),
                (None, None) => (foreground, Some(background)),
            };
        let chrome = chrome::work_out(
            &ChromeSource {
                background,
                foreground,
                selection_background,
                selection_foreground,
                yellow: palette[3],
                blue: palette[4],
            },
            stated_chrome,
        );
        Theme {
            name: name.to_owned(),
            background,
            foreground,
            cursor: stated.cursor.unwrap_or(foreground),
            cursor_text: stated.cursor_text,
            selection_background,
            selection_foreground,
            palette,
            appearance: stated_appearance.unwrap_or_else(|| Appearance::of_background(background)),
            chrome,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The terminal's default background.
    pub fn background(&self) -> Rgb {
        self.background
    }

    /// The terminal's default foreground.
    pub fn foreground(&self) -> Rgb {
        self.foreground
    }

    /// The cursor colour. The foreground when the Theme sets none.
    pub fn cursor(&self) -> Rgb {
        self.cursor
    }

    /// The colour of text under the cursor, if the Theme sets one.
    pub fn cursor_text(&self) -> Option<Rgb> {
        self.cursor_text
    }

    /// The background of selected text.
    pub fn selection_background(&self) -> Rgb {
        self.selection_background
    }

    /// The colour of selected text. `None` means selected text keeps its
    /// own colours.
    pub fn selection_foreground(&self) -> Option<Rgb> {
        self.selection_foreground
    }

    /// All 256 terminal colours. Indexes the Theme leaves unset hold
    /// xterm's standard values.
    pub fn palette(&self) -> &[Rgb; 256] {
        &self.palette
    }

    /// Light or dark: as the Theme states it, otherwise worked out from the
    /// background with [`Appearance::of_background`].
    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// neno's own window colours. Worked out from the terminal colours,
    /// except those a TOML Theme states; worked-out text always reaches
    /// [`MINIMUM_CONTRAST`](crate::MINIMUM_CONTRAST) against its background.
    pub fn chrome(&self) -> &Chrome {
        &self.chrome
    }
}
