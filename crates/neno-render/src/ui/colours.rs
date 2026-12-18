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

/// Text drawn on a shade of its own background (hover, pressed): the same
/// text, adjusted again if the shade took it under 4.5:1.
fn on_shade(text: ThemeRgb, shade: ThemeRgb) -> ThemeRgb {
    text.with_contrast_against(shade, MINIMUM_CONTRAST)
}

/// A banner's or toast's colours, its action buttons included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoticeColours {
    pub(crate) background: Rgb,
    pub(crate) text: Rgb,
    pub(crate) action: Rgb,
    pub(crate) action_text: Rgb,
    pub(crate) action_hover: Rgb,
    pub(crate) action_hover_text: Rgb,
}

impl NoticeColours {
    fn new(background: ThemeRgb, text: ThemeRgb) -> NoticeColours {
        let action = background.mix(text, 40.0 / 255.0);
        let action_hover = background.mix(text, 70.0 / 255.0);
        NoticeColours {
            background: rgb(background),
            text: rgb(text),
            action: rgb(action),
            action_text: rgb(on_shade(text, action)),
            action_hover: rgb(action_hover),
            action_hover_text: rgb(on_shade(text, action_hover)),
        }
    }
}

/// Every colour the widgets draw with, worked out once per Theme. Every
/// text colour reaches 4.5:1 against every background it is drawn on,
/// hovered and pressed states included (the unit tests check each pair).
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
    pub(crate) tab_hover_text: Rgb,
    /// Tab titles in an unfocused window.
    pub(crate) tab_dim: Rgb,
    pub(crate) tab_hover_dim: Rgb,
    pub(crate) tab_divider: Rgb,
    pub(crate) active_tab: Rgb,
    pub(crate) active_tab_text: Rgb,
    pub(crate) dialog: Rgb,
    pub(crate) dialog_text: Rgb,
    pub(crate) dialog_dim: Rgb,
    pub(crate) dialog_border: Rgb,
    /// A hovered list row, and its text.
    pub(crate) hover: Rgb,
    pub(crate) hover_text: Rgb,
    pub(crate) hover_dim: Rgb,
    pub(crate) button: Rgb,
    pub(crate) button_text: Rgb,
    pub(crate) button_hover: Rgb,
    pub(crate) button_hover_text: Rgb,
    pub(crate) button_pressed: Rgb,
    pub(crate) button_pressed_text: Rgb,
    /// The default button: the dialog's colours swapped.
    pub(crate) default_button: Rgb,
    pub(crate) default_button_text: Rgb,
    pub(crate) default_button_hover: Rgb,
    pub(crate) default_button_hover_text: Rgb,
    pub(crate) default_button_pressed: Rgb,
    pub(crate) default_button_pressed_text: Rgb,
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
    /// Info banners and toasts.
    pub(crate) info: NoticeColours,
    /// Warning banners.
    pub(crate) warning: NoticeColours,
    /// The Control bar.
    pub(crate) control: NoticeColours,
    /// What the terminal is tinted towards behind a modal dialog.
    pub(crate) scrim: Rgb,
}

impl WidgetColours {
    /// The widgets' colours for a Theme's chrome colours
    /// (`theme.chrome()`).
    pub fn from_chrome(chrome: &Chrome) -> WidgetColours {
        let c = chrome;
        let toward = |bg: ThemeRgb, fg: ThemeRgb, t: f64| bg.mix(fg, t);
        let tab_hover = toward(c.tab_strip, c.tab_text, 0.08);
        let tab_dim = secondary(c.tab_text, c.tab_strip);
        let hover = toward(c.dialog, c.dialog_text, 0.05);
        let dialog_dim = secondary(c.dialog_text, c.dialog);
        let button = toward(c.dialog, c.dialog_text, 0.12);
        let button_hover = toward(c.dialog, c.dialog_text, 0.2);
        let button_pressed = toward(c.dialog, c.dialog_text, 0.28);
        let default_button_hover = toward(c.dialog_text, c.dialog, 40.0 / 255.0);
        let default_button_pressed = toward(c.dialog_text, c.dialog, 70.0 / 255.0);
        let alert_text = text_on(c.alert, c);
        WidgetColours {
            title_bar: rgb(c.title_bar),
            title_bar_text: rgb(c.title_bar_text),
            title_bar_dim: rgb(secondary(c.title_bar_text, c.title_bar)),
            title_bar_hover: rgb(toward(c.title_bar, c.title_bar_text, 0.12)),
            title_bar_pressed: rgb(toward(c.title_bar, c.title_bar_text, 0.22)),
            tab_strip: rgb(c.tab_strip),
            tab_text: rgb(c.tab_text),
            tab_hover: rgb(tab_hover),
            tab_hover_text: rgb(on_shade(c.tab_text, tab_hover)),
            tab_dim: rgb(tab_dim),
            tab_hover_dim: rgb(on_shade(tab_dim, tab_hover)),
            tab_divider: rgb(toward(c.tab_strip, c.tab_text, 0.25)),
            active_tab: rgb(c.active_tab),
            active_tab_text: rgb(c.active_tab_text),
            dialog: rgb(c.dialog),
            dialog_text: rgb(c.dialog_text),
            dialog_dim: rgb(dialog_dim),
            dialog_border: rgb(toward(c.dialog, c.dialog_text, 0.3)),
            hover: rgb(hover),
            hover_text: rgb(on_shade(c.dialog_text, hover)),
            hover_dim: rgb(on_shade(dialog_dim, hover)),
            button: rgb(button),
            button_text: rgb(on_shade(c.dialog_text, button)),
            button_hover: rgb(button_hover),
            button_hover_text: rgb(on_shade(c.dialog_text, button_hover)),
            button_pressed: rgb(button_pressed),
            button_pressed_text: rgb(on_shade(c.dialog_text, button_pressed)),
            default_button: rgb(c.dialog_text),
            default_button_text: rgb(on_shade(c.dialog, c.dialog_text)),
            default_button_hover: rgb(default_button_hover),
            default_button_hover_text: rgb(on_shade(c.dialog, default_button_hover)),
            default_button_pressed: rgb(default_button_pressed),
            default_button_pressed_text: rgb(on_shade(c.dialog, default_button_pressed)),
            field: rgb(c.active_tab),
            field_text: rgb(c.active_tab_text),
            field_dim: rgb(secondary(c.active_tab_text, c.active_tab)),
            field_border: rgb(toward(c.active_tab, c.active_tab_text, 0.3)),
            focus: rgb(c.dialog_text),
            selection: rgb(c.list_selection),
            selection_text: rgb(c.list_selection_text),
            selection_dim: rgb(secondary(c.list_selection_text, c.list_selection)),
            alert: rgb(c.alert),
            alert_text: rgb(alert_text),
            control_bar: rgb(c.control_bar),
            control_bar_text: rgb(c.control_bar_text),
            info: NoticeColours::new(c.dialog, c.dialog_text),
            warning: NoticeColours::new(c.alert, alert_text),
            control: NoticeColours::new(c.control_bar, c.control_bar_text),
            scrim: rgb(c.active_tab),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neno_theme::{Theme, bundled_themes, read_toml_theme};

    fn theme_rgb(c: Rgb) -> ThemeRgb {
        ThemeRgb::new(c.r, c.g, c.b)
    }

    /// Every pair of text and the background the widgets draw it on, in the
    /// states a user reads them (plain, hovered, pressed, selected).
    /// Disabled buttons are left out: WCAG exempts inactive controls.
    fn text_on_background(c: &WidgetColours) -> Vec<(&'static str, Rgb, Rgb)> {
        let mut pairs = vec![
            ("host name", c.title_bar_text, c.title_bar),
            ("Connection state", c.title_bar_dim, c.title_bar),
            ("Tab", c.tab_text, c.tab_strip),
            ("hovered Tab", c.tab_hover_text, c.tab_hover),
            ("Tab in an unfocused window", c.tab_dim, c.tab_strip),
            (
                "hovered Tab in an unfocused window",
                c.tab_hover_dim,
                c.tab_hover,
            ),
            ("active Tab", c.active_tab_text, c.active_tab),
            ("dialog text", c.dialog_text, c.dialog),
            ("dialog secondary text", c.dialog_dim, c.dialog),
            ("hovered list row", c.hover_text, c.hover),
            ("hovered list row detail", c.hover_dim, c.hover),
            ("selected list row", c.selection_text, c.selection),
            ("selected list row detail", c.selection_dim, c.selection),
            ("button", c.button_text, c.button),
            ("hovered button", c.button_hover_text, c.button_hover),
            ("pressed button", c.button_pressed_text, c.button_pressed),
            ("default button", c.default_button_text, c.default_button),
            (
                "hovered default button",
                c.default_button_hover_text,
                c.default_button_hover,
            ),
            (
                "pressed default button",
                c.default_button_pressed_text,
                c.default_button_pressed,
            ),
            ("text field", c.field_text, c.field),
            ("text field placeholder", c.field_dim, c.field),
            ("Alert", c.alert_text, c.alert),
            ("Control bar", c.control_bar_text, c.control_bar),
        ];
        for (what, n) in [
            ("Info banner or toast", &c.info),
            ("Warning banner", &c.warning),
            ("Control bar", &c.control),
        ] {
            pairs.push((what, n.text, n.background));
            pairs.push((what, n.action_text, n.action));
            pairs.push((what, n.action_hover_text, n.action_hover));
        }
        pairs
    }

    fn unreadable(theme: &Theme) -> Vec<String> {
        let c = WidgetColours::from_chrome(theme.chrome());
        text_on_background(&c)
            .into_iter()
            .filter_map(|(what, text, background)| {
                let ratio = theme_rgb(text).contrast_ratio(theme_rgb(background));
                (ratio < MINIMUM_CONTRAST)
                    .then(|| format!("{}: {what} is {ratio:.2}:1", theme.name()))
            })
            .collect()
    }

    /// The CI check: every bundled Theme's chrome, as the widgets draw it,
    /// passes the contrast rule.
    #[test]
    fn every_bundled_theme_draws_readable_chrome_text() {
        let failures: Vec<String> = bundled_themes()
            .iter()
            .flat_map(|b| unreadable(b.theme()))
            .collect();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn a_low_contrast_theme_gets_readable_chrome_text() {
        let murky = read_toml_theme(
            "Murky",
            "background = \"#6b6b6b\"\nforeground = \"#7a7a7a\"\n\
             selection-background = \"#707070\"\n[palette]\n3 = \"#757060\"\n4 = \"#666a75\"\n",
        )
        .unwrap()
        .theme;
        assert_eq!(unreadable(&murky), Vec::<String>::new());
    }
}
