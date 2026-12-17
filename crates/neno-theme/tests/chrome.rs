//! neno's own window colours (chrome), worked out from a Theme or stated in
//! a TOML Theme.

use neno_theme::{ChromeRole, MINIMUM_CONTRAST, Rgb, Theme, read_ghostty_theme, read_toml_theme};

fn rgb(hex: &str) -> Rgb {
    Rgb::from_hex(hex).expect("test colour")
}

fn toml(contents: &str) -> Theme {
    read_toml_theme("Test", contents).unwrap().theme
}

const READABLE: &str = r##"
background = "#1a1b26"
foreground = "#c0caf5"
selection-background = "#33467c"
selection-foreground = "#c0caf5"

[palette]
3 = "#e0af68"
4 = "#7aa2f7"
"##;

#[test]
fn chrome_takes_its_colours_from_the_theme() {
    let theme = toml(READABLE);
    let chrome = theme.chrome();

    assert_eq!(chrome.active_tab, rgb("#1a1b26"));
    assert_eq!(chrome.alert, rgb("#e0af68"));
    assert_eq!(chrome.control_bar, rgb("#7aa2f7"));
    assert_eq!(chrome.list_selection, rgb("#33467c"));

    // The tab strip and title bar: the background moved a little toward
    // the foreground.
    assert_eq!(chrome.tab_strip, chrome.title_bar);
    assert_ne!(chrome.tab_strip, theme.background());
    let (bg, fg, bar) = (
        theme.background().relative_luminance(),
        theme.foreground().relative_luminance(),
        chrome.tab_strip.relative_luminance(),
    );
    assert!(
        bg < bar && bar < bg + (fg - bg) / 4.0,
        "{}",
        chrome.tab_strip
    );

    // Text already readable keeps the Theme's colours.
    assert_eq!(chrome.title_bar_text, rgb("#c0caf5"));
    assert_eq!(chrome.tab_text, rgb("#c0caf5"));
    assert_eq!(chrome.active_tab_text, rgb("#c0caf5"));
    assert_eq!(chrome.dialog_text, rgb("#c0caf5"));
    assert_eq!(chrome.list_selection_text, rgb("#c0caf5"));
    // On the blue Control bar, the dark background reads better than the
    // light foreground.
    assert_eq!(chrome.control_bar_text, rgb("#1a1b26"));
}

#[test]
fn worked_out_text_is_adjusted_to_readable_contrast() {
    let theme = toml(
        r##"
background = "#5f5f5f"
foreground = "#787878"
selection-background = "#6a6a6a"
selection-foreground = "#707070"

[palette]
3 = "#8f8f40"
4 = "#5a5ac8"
"##,
    );
    let chrome = theme.chrome();
    for (text, background) in ChromeRole::TEXT_ON_BACKGROUND {
        let ratio = chrome.get(text).contrast_ratio(chrome.get(background));
        assert!(
            ratio >= MINIMUM_CONTRAST,
            "{} on {}: {ratio:.2}",
            text.key(),
            background.key()
        );
    }
}

#[test]
fn adjusting_text_keeps_its_hue() {
    // A blue foreground too dark for its background.
    let theme = toml("background = \"#1e2a3a\"\nforeground = \"#2f5f9f\"\n");
    let text = theme.chrome().active_tab_text;
    assert!(text.contrast_ratio(theme.background()) >= MINIMUM_CONTRAST);
    assert!(text.relative_luminance() > theme.foreground().relative_luminance());
    // Still clearly blue: blue the largest channel, red the smallest.
    assert!(text.b > text.g && text.g > text.r, "{text}");
}

#[test]
fn a_toml_theme_can_state_chrome_colours() {
    let loaded = read_toml_theme(
        "Stated",
        r##"
background = "#1a1b26"
foreground = "#c0caf5"

[chrome]
title-bar = "#101014"
title-bar-text = "#a0a0b0"
tab-strip = "#111118"
tab-text = "#9090a0"
active-tab = "#202030"
active-tab-text = "#ffffff"
dialog = "#15151c"
dialog-text = "#e0e0e0"
list-selection = "#303050"
list-selection-text = "#ffffff"
alert = "#ff0000"
control-bar = "#0000aa"
control-bar-text = "#ffffff"
"##,
    )
    .unwrap();
    let chrome = loaded.theme.chrome();

    assert_eq!(chrome.title_bar, rgb("#101014"));
    assert_eq!(chrome.title_bar_text, rgb("#a0a0b0"));
    assert_eq!(chrome.tab_strip, rgb("#111118"));
    assert_eq!(chrome.tab_text, rgb("#9090a0"));
    assert_eq!(chrome.active_tab, rgb("#202030"));
    assert_eq!(chrome.active_tab_text, rgb("#ffffff"));
    assert_eq!(chrome.dialog, rgb("#15151c"));
    assert_eq!(chrome.dialog_text, rgb("#e0e0e0"));
    assert_eq!(chrome.list_selection, rgb("#303050"));
    assert_eq!(chrome.list_selection_text, rgb("#ffffff"));
    assert_eq!(chrome.alert, rgb("#ff0000"));
    assert_eq!(chrome.control_bar, rgb("#0000aa"));
    assert_eq!(chrome.control_bar_text, rgb("#ffffff"));
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn stated_chrome_text_below_readable_contrast_is_used_with_a_warning() {
    let loaded = read_toml_theme(
        "Faint",
        r##"
background = "#1a1b26"
foreground = "#c0caf5"

[chrome]
tab-strip = "#202020"
tab-text = "#303030"
dialog = "#c0caf5"
"##,
    )
    .unwrap();
    let chrome = loaded.theme.chrome();

    // Used exactly as given, but reported, on the text's line.
    assert_eq!(chrome.tab_text, rgb("#303030"));
    assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
    assert_eq!(loaded.warnings[0].line, Some(7));
    assert!(loaded.warnings[0].message.contains("`tab-text`"));
    assert!(loaded.warnings[0].message.contains("4.5:1"));

    // Worked-out text on a stated background is still made readable.
    assert!(chrome.dialog_text.contrast_ratio(chrome.dialog) >= MINIMUM_CONTRAST);
}

#[test]
fn an_unknown_chrome_key_is_an_error_on_its_line() {
    let error = read_toml_theme(
        "Typo",
        "background = \"#1a1b26\"\nforeground = \"#c0caf5\"\n\n[chrome]\ntab_strip = \"#000000\"\n",
    )
    .unwrap_err();
    assert_eq!(error.errors[0].line, Some(5));
    assert!(
        error.errors[0].message.contains("did you mean `tab-strip`"),
        "{error}"
    );
}

#[test]
fn ghostty_files_always_get_worked_out_chrome() {
    let theme = read_ghostty_theme(
        "Ghost",
        "background = #1a1b26\nforeground = #c0caf5\npalette = 4=#7aa2f7\n",
    )
    .unwrap()
    .theme;
    assert_eq!(theme.chrome().active_tab, rgb("#1a1b26"));
    assert_eq!(theme.chrome().control_bar, rgb("#7aa2f7"));
}
