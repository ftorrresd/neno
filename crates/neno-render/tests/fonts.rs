//! Font settings: family and size, the user's fonts found without the
//! fontconfig library, and fallback for characters the font lacks.

use std::path::Path;

use neno_render::{
    EMBEDDED_FAMILY, FontError, FontSettings, Fonts, Frame, TerminalRenderer, UiState,
};
use neno_vt::{RenderState, Terminal};

fn render(renderer: &mut TerminalRenderer, text: &str) -> Frame {
    let mut terminal = Terminal::new(10, 1).unwrap();
    terminal.write(b"\x1b[?25l");
    terminal.write(text.as_bytes());
    let mut state = RenderState::new().unwrap();
    state.update(&mut terminal).unwrap();
    let cell = renderer.cell_size();
    let pad = renderer.padding();
    renderer.render(
        &UiState::new(pad * 2 + cell.width * 10, pad * 2 + cell.height),
        &mut state,
    );
    renderer.frame().clone()
}

#[test]
fn a_bigger_font_size_gives_bigger_cells() {
    let mut renderer =
        TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
    let small = renderer.cell_size();
    renderer
        .set_font(&FontSettings {
            family: None,
            size: 24.0,
        })
        .unwrap();
    let big = renderer.cell_size();
    assert!(
        big.width.abs_diff(small.width * 2) <= 1,
        "{small:?} {big:?}"
    );
    assert!(
        big.height.abs_diff(small.height * 2) <= 1,
        "{small:?} {big:?}"
    );
}

#[test]
fn bad_font_settings_are_refused() {
    let unknown = FontSettings {
        family: Some("No Such Font".to_owned()),
        size: 12.0,
    };
    assert_eq!(
        TerminalRenderer::new(Fonts::embedded(), &unknown, 1.0).err(),
        Some(FontError::UnknownFamily("No Such Font".to_owned()))
    );
    let zero = FontSettings {
        family: None,
        size: 0.0,
    };
    assert_eq!(
        TerminalRenderer::new(Fonts::embedded(), &zero, 1.0).err(),
        Some(FontError::InvalidSize)
    );
    let mut renderer =
        TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
    assert!(renderer.set_font(&unknown).is_err());
    assert_eq!(renderer.font(), &FontSettings::default());
}

#[test]
fn settings_the_fonts_cannot_draw_fall_back_to_the_embedded_font() {
    let fonts = Fonts::embedded();
    let missing = FontSettings {
        family: Some("No Such Font".to_owned()),
        size: 18.0,
    };

    // The embedded family, at the size asked for.
    assert_eq!(
        fonts.usable(&missing),
        (
            FontSettings {
                family: None,
                size: 18.0
            },
            Some(FontError::UnknownFamily("No Such Font".to_owned()))
        )
    );
    for size in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        let bad = FontSettings { family: None, size };
        assert_eq!(
            fonts.usable(&bad),
            (FontSettings::default(), Some(FontError::InvalidSize))
        );
    }
    // Settings that work are kept as they are.
    let fine = FontSettings {
        family: Some(EMBEDDED_FAMILY.to_uppercase()),
        size: 9.5,
    };
    assert_eq!(fonts.usable(&fine), (fine.clone(), None));
    assert!(TerminalRenderer::new(fonts, &fine, 1.0).is_ok());
}

#[test]
fn fonts_in_a_user_directory_are_found_and_used() {
    // A user's font directory holding one font file.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("user-fonts");
    std::fs::create_dir_all(&dir).unwrap();
    let font =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts/JetBrainsMonoNerdFontMono-Regular.ttf");
    std::fs::copy(&font, dir.join("user.ttf")).unwrap();

    let mut fonts = Fonts::empty();
    assert!(!fonts.has_family(EMBEDDED_FAMILY));
    fonts.load_fonts_dir(&dir);
    assert!(fonts.has_family(EMBEDDED_FAMILY));
    assert!(
        fonts.has_family(&EMBEDDED_FAMILY.to_uppercase()),
        "case-insensitive"
    );

    let settings = FontSettings {
        family: Some(EMBEDDED_FAMILY.to_lowercase()),
        size: 12.0,
    };
    let mut from_dir = TerminalRenderer::new(fonts, &settings, 1.0).unwrap();
    let mut embedded =
        TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
    assert!(render(&mut from_dir, "Hello") == render(&mut embedded, "Hello"));
}

/// Installed fonts are read from the directories `fonts.conf` names, by a
/// pure-Rust parser: the fontconfig (and FreeType) libraries are never
/// loaded. What's installed differs between machines, so the checks that
/// need a particular font only run where it exists.
#[test]
fn installed_fonts_are_found_without_the_fontconfig_library() {
    let fonts = Fonts::with_system_fonts();
    assert!(fonts.has_family(EMBEDDED_FAMILY));
    let families = fonts.families();
    eprintln!("installed families: {families:?}");

    let mut embedded =
        TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
    let mut system = TerminalRenderer::new(fonts, &FontSettings::default(), 1.0).unwrap();

    // Another monospaced family, if one is installed, draws differently.
    let other = [
        "DejaVu Sans Mono",
        "Source Code Pro",
        "Liberation Mono",
        "Noto Sans Mono",
    ]
    .into_iter()
    .find(|f| system.fonts().has_family(f));
    if let Some(family) = other {
        let plain = render(&mut system, "Hello");
        system
            .set_font(&FontSettings {
                family: Some(family.to_owned()),
                size: 12.0,
            })
            .unwrap();
        assert!(
            render(&mut system, "Hello") != plain,
            "{family} looks like the embedded font"
        );
        system.set_font(&FontSettings::default()).unwrap();
    }

    // A character the embedded font lacks comes from an installed font
    // (DejaVu Sans has circled digits) instead of the missing-glyph box.
    if system.fonts().has_family("DejaVu Sans") {
        assert!(render(&mut system, "\u{2460}") != render(&mut embedded, "\u{2460}"));
    }

    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    assert!(!maps.contains("libfontconfig"), "libfontconfig is loaded");
    assert!(!maps.contains("libfreetype"), "libfreetype is loaded");
}
