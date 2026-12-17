//! Ghostty theme files, read as downloaded.

use neno_theme::{Appearance, Rgb, read_ghostty_theme};

fn rgb(hex: &str) -> Rgb {
    Rgb::from_hex(hex).expect("test colour")
}

/// catppuccin/ghostty's `catppuccin-latte.conf`, as published.
const CATPPUCCIN_LATTE: &str = "\
palette = 0=#5c5f77
palette = 1=#d20f39
palette = 2=#40a02b
palette = 3=#df8e1d
palette = 4=#1e66f5
palette = 5=#ea76cb
palette = 6=#179299
palette = 7=#acb0be
palette = 8=#6c6f85
palette = 9=#de293e
palette = 10=#49af3d
palette = 11=#eea02d
palette = 12=#456eff
palette = 13=#fe85d8
palette = 14=#2d9fa8
palette = 15=#bcc0cc
background = eff1f5
foreground = 4c4f69
cursor-color = dc8a78
cursor-text = eff1f5
selection-background = d8dae1
selection-foreground = 4c4f69
split-divider-color = ccd0da
";

#[test]
fn a_downloaded_ghostty_file_reads_unchanged() {
    let loaded = read_ghostty_theme("catppuccin-latte.conf", CATPPUCCIN_LATTE).unwrap();
    let theme = &loaded.theme;

    assert_eq!(theme.name(), "catppuccin-latte.conf");
    assert_eq!(theme.background(), rgb("#eff1f5"));
    assert_eq!(theme.foreground(), rgb("#4c4f69"));
    assert_eq!(theme.cursor(), rgb("#dc8a78"));
    assert_eq!(theme.cursor_text(), Some(rgb("#eff1f5")));
    assert_eq!(theme.selection_background(), rgb("#d8dae1"));
    assert_eq!(theme.selection_foreground(), Some(rgb("#4c4f69")));
    assert_eq!(theme.palette()[0], rgb("#5c5f77"));
    assert_eq!(theme.palette()[9], rgb("#de293e"));
    assert_eq!(theme.palette()[15], rgb("#bcc0cc"));
    assert_eq!(theme.palette()[16], rgb("#000000"));
    assert_eq!(theme.appearance(), Appearance::Light);

    // Keys that aren't Theme colours are ignored, with a warning.
    assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
    assert_eq!(loaded.warnings[0].line, Some(23));
    assert!(loaded.warnings[0].message.contains("`split-divider-color`"));
}

#[test]
fn ghostty_line_syntax_is_followed() {
    let loaded = read_ghostty_theme(
        "Odd",
        "\u{feff}# a comment\r\n\
         \r\n\
         background = \"#101010\"\r\n\
         \x20 foreground=#FFF  \r\n\
         palette = 0x0f = #abc\r\n\
         palette=1=rgb:ff/8/0\r\n\
         palette = 2 = 336699\r\n\
         cursor-color = #000000000000\r\n",
    )
    .unwrap();
    let theme = &loaded.theme;

    assert_eq!(theme.background(), rgb("#101010"));
    assert_eq!(theme.foreground(), rgb("#ffffff"));
    assert_eq!(theme.palette()[15], rgb("#aabbcc"));
    assert_eq!(theme.palette()[1], rgb("#ff8800"));
    assert_eq!(theme.palette()[2], rgb("#336699"));
    assert_eq!(theme.cursor(), rgb("#000000"));
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn an_empty_value_puts_the_default_back() {
    let theme = read_ghostty_theme(
        "Reset",
        "background = #111111\nforeground = #eeeeee\nbackground =\n",
    )
    .unwrap()
    .theme;
    // Ghostty's own default background.
    assert_eq!(theme.background(), rgb("#282c34"));
    assert_eq!(theme.foreground(), rgb("#eeeeee"));
}

/// Found by fuzzing: a colour with a character outside ASCII where its
/// hex digits go made the reader slice inside it and panic.
#[test]
fn a_colour_with_other_characters_is_an_error_not_a_crash() {
    for colour in [
        "#aaa\u{51a}a",
        "#a\u{51a}",
        "a\u{51a}",
        "\u{e9}\u{e9}\u{e9}",
    ] {
        let error = read_ghostty_theme("Odd", &format!("background = {colour}\n")).unwrap_err();
        assert_eq!(error.errors[0].line, Some(1), "{error}");
    }
}

#[test]
fn every_error_names_the_line_it_is_on() {
    let error = read_ghostty_theme(
        "Bad",
        "background = #1a1b26\n\
         foreground = #12345g\n\
         palette = 256=#000000\n\
         palette = 3\n\
         cursor-color = black\n\
         selection-background\n",
    )
    .unwrap_err();

    let lines: Vec<_> = error.errors.iter().map(|e| e.line).collect();
    assert_eq!(
        lines,
        [Some(2), Some(3), Some(4), Some(5), Some(6)],
        "{error}"
    );
    assert!(error.errors[0].message.contains("#12345g"), "{error}");
    assert!(error.errors[1].message.contains("0 to 255"), "{error}");
    assert!(error.errors[3].message.contains("colour names"), "{error}");
}

#[test]
fn selection_and_cursor_follow_ghostty() {
    // Ghostty draws selected text in the window background unless the file
    // says otherwise, even when it sets a selection background.
    let theme = read_ghostty_theme(
        "Selection",
        "background = #1a1b26\nforeground = #c0caf5\nselection-background = #283457\n",
    )
    .unwrap()
    .theme;
    assert_eq!(theme.selection_background(), rgb("#283457"));
    assert_eq!(theme.selection_foreground(), Some(rgb("#1a1b26")));
    assert_eq!(theme.cursor(), rgb("#c0caf5"));
    assert_eq!(theme.cursor_text(), None);
}

#[test]
fn cell_colours_are_kept_where_neno_can_follow_them() {
    let loaded = read_ghostty_theme(
        "Cells",
        "background = #1a1b26\n\
         foreground = #c0caf5\n\
         selection-background = #283457\n\
         selection-foreground = cell-foreground\n\
         cursor-text = cell-background\n\
         cursor-color = cell-foreground\n\
         selection-background = cell-background\n",
    )
    .unwrap();
    let theme = &loaded.theme;

    // Selected text keeps its own colour, and text under the cursor takes
    // the cell's background: both are what neno does anyway.
    assert_eq!(theme.selection_foreground(), None);
    assert_eq!(theme.cursor_text(), None);
    // neno has no cursor that follows the cell, nor a selection background
    // that does: those lines are ignored, with a warning.
    assert_eq!(theme.cursor(), rgb("#c0caf5"));
    assert_eq!(theme.selection_background(), rgb("#283457"));
    let lines: Vec<_> = loaded.warnings.iter().map(|w| w.line).collect();
    assert_eq!(lines, [Some(6), Some(7)], "{:?}", loaded.warnings);
}
