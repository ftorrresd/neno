//! The widget kit's colours, all from the Theme's chrome colours (ADR
//! 0015). A few shades are worked out here (hover backgrounds, secondary
//! text, borders); any text among them is kept at 4.5:1 against its
//! background, like the chrome text itself.

use neno_theme::{Chrome, MINIMUM_CONTRAST};
use neno_vt::Rgb;

type ThemeRgb = neno_theme::Rgb;

fn rgb(c: ThemeRgb) -> Rgb {
    Rgb::new(c.r, c.g, c.b)
}

/// Secondary text: `text` a third of the way to `background`, but still
/// readable.
fn secondary(text: ThemeRgb, background: ThemeRgb) -> ThemeRgb {
    text.mix(background, 0.35)
        .with_contrast_against(background, MINIMUM_CONTRAST)
}

/// Whichever of the terminal's background and foreground reads better on
/// `background`, kept readable.
fn text_on(background: ThemeRgb, chrome: &Chrome) -> ThemeRgb {
    let (dark, light) = (chrome.active_tab, chrome.active_tab_text);
    let best = if dark.contrast_ratio(background) >= light.contrast_ratio(background) {
        dark
    } else {
        light
    };
    best.with_contrast_against(background, MINIMUM_CONTRAST)
}

/// Every colour the widgets draw with, worked out once per Theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetColours {
    pub(crate) title_bar: Rgb,
    pub(crate) title_bar_text: Rgb,
    pub(crate) title_bar_dim: Rgb,
    pub(crate) title_bar_hover: Rgb,
    pub(crate) title_bar_pressed: Rgb,
    pub(crate) tab_strip: Rgb,
    pub(crate) tab_text: Rgb,
    pub(crate) tab_hover: Rgb,
    pub(crate) tab_divider: Rgb,
    pub(crate) active_tab: Rgb,
    pub(crate) active_tab_text: Rgb,
    pub(crate) dialog: Rgb,
    pub(crate) dialog_text: Rgb,
    pub(crate) dialog_dim: Rgb,
    pub(crate) dialog_border: Rgb,
    pub(crate) hover: Rgb,
    pub(crate) button: Rgb,
    pub(crate) button_hover: Rgb,
    pub(crate) button_pressed: Rgb,
    pub(crate) field: Rgb,
    pub(crate) field_text: Rgb,
    pub(crate) field_dim: Rgb,
    pub(crate) field_border: Rgb,
    pub(crate) focus: Rgb,
    pub(crate) selection: Rgb,
    pub(crate) selection_text: Rgb,
    pub(crate) selection_dim: Rgb,
    pub(crate) alert: Rgb,
    pub(crate) alert_text: Rgb,
    pub(crate) control_bar: Rgb,
    pub(crate) control_bar_text: Rgb,
    /// What the terminal is tinted towards behind a modal dialog.
    pub(crate) scrim: Rgb,
}

impl WidgetColours {
    /// The widgets' colours for a Theme's chrome colours
    /// (`theme.chrome()`).
    pub fn from_chrome(chrome: &Chrome) -> WidgetColours {
        let c = chrome;
        let toward = |bg: ThemeRgb, fg: ThemeRgb, t: f64| rgb(bg.mix(fg, t));
        WidgetColours {
            title_bar: rgb(c.title_bar),
            title_bar_text: rgb(c.title_bar_text),
            title_bar_dim: rgb(secondary(c.title_bar_text, c.title_bar)),
            title_bar_hover: toward(c.title_bar, c.title_bar_text, 0.12),
            title_bar_pressed: toward(c.title_bar, c.title_bar_text, 0.22),
            tab_strip: rgb(c.tab_strip),
            tab_text: rgb(c.tab_text),
            tab_hover: toward(c.tab_strip, c.tab_text, 0.08),
            tab_divider: toward(c.tab_strip, c.tab_text, 0.25),
            active_tab: rgb(c.active_tab),
            active_tab_text: rgb(c.active_tab_text),
            dialog: rgb(c.dialog),
            dialog_text: rgb(c.dialog_text),
            dialog_dim: rgb(secondary(c.dialog_text, c.dialog)),
            dialog_border: toward(c.dialog, c.dialog_text, 0.3),
            hover: toward(c.dialog, c.dialog_text, 0.05),
            button: toward(c.dialog, c.dialog_text, 0.12),
            button_hover: toward(c.dialog, c.dialog_text, 0.2),
            button_pressed: toward(c.dialog, c.dialog_text, 0.28),
            field: rgb(c.active_tab),
            field_text: rgb(c.active_tab_text),
            field_dim: rgb(secondary(c.active_tab_text, c.active_tab)),
            field_border: toward(c.active_tab, c.active_tab_text, 0.3),
            focus: rgb(c.dialog_text),
            selection: rgb(c.list_selection),
            selection_text: rgb(c.list_selection_text),
            selection_dim: rgb(secondary(c.list_selection_text, c.list_selection)),
            alert: rgb(c.alert),
            alert_text: rgb(text_on(c.alert, c)),
            control_bar: rgb(c.control_bar),
            control_bar_text: rgb(c.control_bar_text),
            scrim: rgb(c.active_tab),
        }
    }
}
