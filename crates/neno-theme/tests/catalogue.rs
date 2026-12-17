//! The bundled Theme catalogue (ADR 0015).

use std::collections::BTreeSet;
use std::path::PathBuf;

use neno_theme::{
    Appearance, ChromeRole, DEFAULT_THEME, MINIMUM_CONTRAST, Rgb, Theme, bundled_theme,
    bundled_themes, default_theme,
};

fn rgb(hex: &str) -> Rgb {
    Rgb::from_hex(hex).expect("test colour")
}

fn bundled(name: &str) -> &'static Theme {
    bundled_themes()
        .iter()
        .find(|b| b.theme().name() == name)
        .unwrap_or_else(|| panic!("{name} is not bundled"))
        .theme()
}

#[test]
fn a_bundled_theme_is_found_by_name_in_any_case() {
    let latte = bundled_theme("catppuccin LATTE").expect("Catppuccin Latte");
    assert_eq!(latte.name(), "Catppuccin Latte");
    assert_eq!(
        bundled_theme("ROSÉ PINE").map(Theme::name),
        Some("Rosé Pine")
    );
    assert_eq!(bundled_theme("Rose Pine"), None);
    assert_eq!(bundled_theme(""), None);
}

#[test]
fn neno_starts_in_tokyo_night() {
    assert_eq!(DEFAULT_THEME, "Tokyo Night");
    assert_eq!(default_theme().name(), "Tokyo Night");
    // Tokyo Night's background, from its README's palette.
    assert_eq!(default_theme().background(), rgb("#1a1b26"));
    assert_eq!(default_theme().appearance(), Appearance::Dark);
}

#[test]
fn about_forty_themes_from_eleven_families() {
    let themes = bundled_themes();
    assert!((35..=45).contains(&themes.len()), "{} Themes", themes.len());

    let families: BTreeSet<&str> = themes.iter().map(|b| b.family()).collect();
    let expected: BTreeSet<&str> = [
        "Dracula",
        "Tokyo Night",
        "Rosé Pine",
        "Catppuccin",
        "Gruvbox",
        "Everforest",
        "Kanagawa",
        "One",
        "GitHub",
        "Solarized",
        "Nord",
    ]
    .into();
    assert_eq!(families, expected);

    let names: BTreeSet<&str> = themes.iter().map(|b| b.theme().name()).collect();
    for name in [
        "Dracula",
        "Alucard",
        "Tokyo Night",
        "Tokyo Night Storm",
        "Tokyo Night Light",
        "Rosé Pine",
        "Rosé Pine Moon",
        "Rosé Pine Dawn",
        "Catppuccin Latte",
        "Catppuccin Frappé",
        "Catppuccin Macchiato",
        "Catppuccin Mocha",
        "Gruvbox Dark Hard",
        "Gruvbox Dark Medium",
        "Gruvbox Dark Soft",
        "Gruvbox Light Hard",
        "Gruvbox Light Medium",
        "Gruvbox Light Soft",
        "Everforest Dark Hard",
        "Everforest Dark Medium",
        "Everforest Dark Soft",
        "Everforest Light Hard",
        "Everforest Light Medium",
        "Everforest Light Soft",
        "Kanagawa Wave",
        "Kanagawa Dragon",
        "Kanagawa Lotus",
        "One Dark",
        "One Light",
        "GitHub Light Default",
        "GitHub Light High Contrast",
        "GitHub Light Colorblind",
        "GitHub Dark Default",
        "GitHub Dark High Contrast",
        "GitHub Dark Colorblind",
        "GitHub Dark Dimmed",
        "Solarized Dark",
        "Solarized Light",
        "Nord",
    ] {
        assert!(names.contains(name), "{name} is missing");
    }

    // Nord ships dark only.
    let nord: Vec<_> = themes.iter().filter(|b| b.family() == "Nord").collect();
    assert_eq!(nord.len(), 1);
    assert_eq!(nord[0].theme().appearance(), Appearance::Dark);
}

#[test]
fn light_variants_are_light_and_the_rest_dark() {
    let light_words = ["Light", "Latte", "Dawn", "Lotus", "Alucard"];
    for bundled in bundled_themes() {
        let theme = bundled.theme();
        let expected = if light_words.iter().any(|w| theme.name().contains(w)) {
            Appearance::Light
        } else {
            Appearance::Dark
        };
        assert_eq!(theme.appearance(), expected, "{}", theme.name());
    }
}

#[test]
fn bundled_colours_come_from_their_upstream_sources() {
    // Each value below was read from the upstream file by hand.
    let dracula = bundled("Dracula");
    assert_eq!(dracula.background(), rgb("#282a36"));
    assert_eq!(dracula.palette()[4], rgb("#bd93f9"));
    assert_eq!(dracula.selection_background(), rgb("#44475a"));

    let alucard = bundled("Alucard");
    assert_eq!(alucard.background(), rgb("#fffbeb"));
    assert_eq!(alucard.palette()[1], rgb("#cb3a2a"));
    assert_eq!(alucard.palette()[15], rgb("#2c2b31"));

    let tokyo_night = bundled("Tokyo Night");
    assert_eq!(tokyo_night.foreground(), rgb("#a9b1d6"));
    assert_eq!(tokyo_night.cursor(), rgb("#c0caf5"));
    assert_eq!(tokyo_night.palette()[1], rgb("#f7768e"));
    assert_eq!(tokyo_night.palette()[15], rgb("#acb0d0"));
    // editor.selectionBackground #515c7e4d over #1a1b26: 0x4d/255 = 0.302
    // of the way, so 0x1a + 0.302 × (0x51 − 0x1a) = 0x2b, and so on.
    assert_eq!(tokyo_night.selection_background(), rgb("#2b2f41"));
    assert_eq!(bundled("Tokyo Night Storm").background(), rgb("#24283b"));
    assert_eq!(bundled("Tokyo Night Light").background(), rgb("#e6e7ed"));

    assert_eq!(bundled("Rosé Pine").background(), rgb("#191724"));
    assert_eq!(bundled("Catppuccin Latte").palette()[9], rgb("#de293e"));
    assert_eq!(bundled("Kanagawa Lotus").background(), rgb("#f2ecbc"));

    let gruvbox = bundled("Gruvbox Dark Hard");
    assert_eq!(gruvbox.background(), rgb("#1d2021"));
    assert_eq!(gruvbox.foreground(), rgb("#ebdbb2"));
    assert_eq!(gruvbox.palette()[0], rgb("#1d2021"));
    assert_eq!(gruvbox.palette()[1], rgb("#cc241d"));
    assert_eq!(gruvbox.palette()[8], rgb("#928374"));
    assert_eq!(gruvbox.palette()[9], rgb("#fb4934"));
    assert_eq!(bundled("Gruvbox Dark Medium").background(), rgb("#282828"));
    let gruvbox_light = bundled("Gruvbox Light Soft");
    assert_eq!(gruvbox_light.background(), rgb("#f2e5bc"));
    assert_eq!(gruvbox_light.palette()[9], rgb("#9d0006"));

    let everforest = bundled("Everforest Dark Medium");
    assert_eq!(everforest.background(), rgb("#2d353b"));
    assert_eq!(everforest.foreground(), rgb("#d3c6aa"));
    assert_eq!(everforest.palette()[0], rgb("#475258"));
    assert_eq!(everforest.palette()[2], rgb("#a7c080"));
    assert_eq!(everforest.selection_background(), rgb("#543a48"));
    let everforest_light = bundled("Everforest Light Hard");
    assert_eq!(everforest_light.background(), rgb("#fffbef"));
    assert_eq!(everforest_light.palette()[0], rgb("#5c6a72"));
    assert_eq!(everforest_light.palette()[7], rgb("#edeada"));

    let one = bundled("One Dark");
    assert_eq!(one.background(), rgb("#282c34"));
    assert_eq!(one.palette()[1], rgb("#e06c75"));
    assert_eq!(bundled("One Light").background(), rgb("#fafafa"));

    let github = bundled("GitHub Dark Default");
    assert_eq!(github.background(), rgb("#0d1117"));
    assert_eq!(github.palette()[1], rgb("#ff7b72"));
    assert_eq!(bundled("GitHub Dark Dimmed").background(), rgb("#212830"));

    let solarized = bundled("Solarized Dark");
    assert_eq!(solarized.background(), rgb("#002b36"));
    assert_eq!(solarized.foreground(), rgb("#839496"));
    assert_eq!(solarized.palette()[0], rgb("#073642"));
    assert_eq!(solarized.palette()[8], rgb("#002b36"));
    assert_eq!(solarized.palette()[9], rgb("#cb4b16"));
    let solarized_light = bundled("Solarized Light");
    assert_eq!(solarized_light.background(), rgb("#fdf6e3"));
    assert_eq!(solarized_light.foreground(), rgb("#657b83"));

    let nord = bundled("Nord");
    assert_eq!(nord.background(), rgb("#2e3440"));
    assert_eq!(nord.foreground(), rgb("#d8dee9"));
    assert_eq!(nord.palette()[0], rgb("#3b4252"));
    assert_eq!(nord.palette()[14], rgb("#8fbcbb"));
}

#[test]
fn every_bundled_theme_sets_the_sixteen_terminal_colours_itself() {
    for bundled in bundled_themes() {
        let theme = bundled.theme();
        // The 16 differ from xterm's defaults as a set (a Theme may share a
        // single colour with xterm, such as black).
        let xterm = [
            "#000000", "#cd0000", "#00cd00", "#cdcd00", "#0000ee", "#cd00cd", "#00cdcd", "#e5e5e5",
            "#7f7f7f", "#ff0000", "#00ff00", "#ffff00", "#5c5cff", "#ff00ff", "#00ffff", "#ffffff",
        ];
        let same = (0..16)
            .filter(|&i| theme.palette()[i] == rgb(xterm[i]))
            .count();
        assert!(same <= 2, "{}: {same} of 16 are xterm's", theme.name());
    }
}

#[test]
fn every_bundled_themes_chrome_is_readable() {
    for bundled in bundled_themes() {
        let chrome = bundled.theme().chrome();
        for (text, background) in ChromeRole::TEXT_ON_BACKGROUND {
            let ratio = chrome.get(text).contrast_ratio(chrome.get(background));
            assert!(
                ratio >= MINIMUM_CONTRAST,
                "{}: {} on {} is {ratio:.2}:1",
                bundled.theme().name(),
                text.key(),
                background.key()
            );
        }
    }
}

fn licenses_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../licenses")
}

#[test]
fn every_bundled_theme_has_a_recorded_source_and_licence() {
    let notices = std::fs::read_to_string(licenses_dir().join("README.md")).unwrap();
    for bundled in bundled_themes() {
        let name = bundled.theme().name();
        let source = bundled.source();

        assert!(
            source.repository.starts_with("https://github.com/"),
            "{name}: {}",
            source.repository
        );
        assert_eq!(source.commit.len(), 40, "{name}");
        assert!(
            source.commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "{name}"
        );
        assert!(!bundled.upstream_file().is_empty(), "{name}");
        assert_eq!(source.licence, "MIT", "{name}");

        assert!(!source.licence_files.is_empty(), "{name}");
        for file in source.licence_files {
            let text = std::fs::read_to_string(licenses_dir().join(file))
                .unwrap_or_else(|e| panic!("{name}: licenses/{file}: {e}"));
            assert!(!text.trim().is_empty(), "{name}: licenses/{file} is empty");
        }

        // The licence notices list the Theme with its source and commit.
        let row = notices
            .lines()
            .find(|line| {
                line.starts_with('|') && line.split('|').nth(1).map(str::trim) == Some(name)
            })
            .unwrap_or_else(|| panic!("licenses/README.md does not list {name}"));
        assert!(row.contains(source.repository), "{name}: {row}");
        assert!(row.contains(source.commit), "{name}: {row}");
        assert!(row.contains(source.licence), "{name}: {row}");
    }
}
