//! neno's TOML Theme format, read through the public API.

use neno_theme::{Appearance, Rgb, read_toml_theme};

fn rgb(hex: &str) -> Rgb {
    Rgb::from_hex(hex).expect("test colour")
}

#[test]
fn unset_terminal_colours_keep_the_standard_xterm_values() {
    let loaded = read_toml_theme(
        "Mine",
        r##"
background = "#1a1b26"
foreground = "#c0caf5"

[palette]
1 = "#f7768e"
"##,
    )
    .unwrap();
    let theme = &loaded.theme;

    assert_eq!(theme.name(), "Mine");
    assert_eq!(theme.background(), rgb("#1a1b26"));
    assert_eq!(theme.foreground(), rgb("#c0caf5"));
    assert_eq!(theme.palette()[1], rgb("#f7768e"));
    // xterm's own defaults for everything the Theme leaves unset.
    assert_eq!(theme.palette()[0], rgb("#000000"));
    assert_eq!(theme.palette()[4], rgb("#0000ee"));
    assert_eq!(theme.palette()[7], rgb("#e5e5e5"));
    assert_eq!(theme.palette()[8], rgb("#7f7f7f"));
    assert_eq!(theme.palette()[12], rgb("#5c5cff"));
    assert_eq!(theme.palette()[15], rgb("#ffffff"));
    assert_eq!(theme.palette()[16], rgb("#000000"));
    assert_eq!(theme.palette()[67], rgb("#5f87af"));
    assert_eq!(theme.palette()[196], rgb("#ff0000"));
    assert_eq!(theme.palette()[231], rgb("#ffffff"));
    assert_eq!(theme.palette()[232], rgb("#080808"));
    assert_eq!(theme.palette()[255], rgb("#eeeeee"));
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

fn read(contents: &str) -> neno_theme::Theme {
    read_toml_theme("Test", contents).unwrap().theme
}

#[test]
fn light_or_dark_comes_from_the_background_unless_the_theme_states_it() {
    let dark = read("background = \"#1a1b26\"\nforeground = \"#c0caf5\"\n");
    assert_eq!(dark.appearance(), Appearance::Dark);

    let light = read("background = \"#fdf6e3\"\nforeground = \"#657b83\"\n");
    assert_eq!(light.appearance(), Appearance::Light);

    // Ghostty's rule: brightness 0.2126 R + 0.7152 G + 0.0722 B of the
    // stored channels, light above 0.5. #a0a0a0 is 0.63, so light.
    let grey = read("background = \"#a0a0a0\"\nforeground = \"#000000\"\n");
    assert_eq!(grey.appearance(), Appearance::Light);
    let dim_grey = read("background = \"#7f7f7f\"\nforeground = \"#ffffff\"\n");
    assert_eq!(dim_grey.appearance(), Appearance::Dark);

    let stated =
        read("background = \"#1a1b26\"\nforeground = \"#c0caf5\"\nappearance = \"light\"\n");
    assert_eq!(stated.appearance(), Appearance::Light);
}

#[test]
fn cursor_and_selection_have_defaults() {
    let theme = read("background = \"#1a1b26\"\nforeground = \"#c0caf5\"\n");
    assert_eq!(theme.cursor(), rgb("#c0caf5"));
    assert_eq!(theme.cursor_text(), None);
    // No selection colours: selected text shows the default colours swapped.
    assert_eq!(theme.selection_background(), rgb("#c0caf5"));
    assert_eq!(theme.selection_foreground(), Some(rgb("#1a1b26")));

    let theme = read(
        r##"
background = "#1a1b26"
foreground = "#c0caf5"
cursor = "#ff9e64"
cursor-text = "#000000"
selection-background = "#283457"
"##,
    );
    assert_eq!(theme.cursor(), rgb("#ff9e64"));
    assert_eq!(theme.cursor_text(), Some(rgb("#000000")));
    assert_eq!(theme.selection_background(), rgb("#283457"));
    // Only a selection background: selected text keeps its own colours.
    assert_eq!(theme.selection_foreground(), None);
}

#[test]
fn every_error_names_the_line_it_is_on() {
    let error = read_toml_theme(
        "Bad",
        r##"background = "#1a1b26"
foreground = "#c0caf5"
cursor = "#12345"
selection-bg = "#000000"
appearance = "dim"

[palette]
3 = "#e0af68"
300 = "#ffffff"
4 = 12
"##,
    )
    .unwrap_err();

    let lines: Vec<_> = error.errors.iter().map(|e| e.line).collect();
    assert_eq!(lines, [Some(3), Some(4), Some(5), Some(9), Some(10)]);
    assert!(error.errors[0].message.contains("\"#12345\""), "{error}");
    assert!(
        error.errors[1].message.contains("`selection-bg`"),
        "{error}"
    );
    assert!(
        error.errors[2].message.contains("\"light\" or \"dark\""),
        "{error}"
    );
    assert!(error.errors[3].message.contains("0 to 255"), "{error}");
    assert!(error.to_string().starts_with("line 3: "), "{error}");
}

#[test]
fn a_toml_syntax_error_names_its_line() {
    let error = read_toml_theme(
        "Bad",
        "background = \"#1a1b26\"\nforeground = \"#c0caf5\"\ncursor = \n",
    )
    .unwrap_err();
    assert_eq!(error.errors.len(), 1);
    assert_eq!(error.errors[0].line, Some(3), "{error}");
}

#[test]
fn a_theme_needs_a_background_and_a_foreground() {
    let error = read_toml_theme("Bad", "foreground = \"#c0caf5\"\n").unwrap_err();
    assert_eq!(error.errors.len(), 1, "{error}");
    assert!(error.errors[0].message.contains("`background`"), "{error}");
}

#[test]
fn ghostty_key_names_get_a_hint() {
    let error = read_toml_theme(
        "Bad",
        "background = \"#1a1b26\"\nforeground = \"#c0caf5\"\ncursor-color = \"#ffffff\"\n",
    )
    .unwrap_err();
    assert_eq!(error.errors[0].line, Some(3));
    assert!(
        error.errors[0].message.contains("did you mean `cursor`"),
        "{error}"
    );
}
