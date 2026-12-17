//! The terminal font in the config file (`[font]`): what `Config::parse`
//! reads, and the problems it reports with line numbers. The same checks
//! run in `neno config check` (`crates/neno/tests/config_cli.rs`), which
//! also knows the installed font families.

use std::collections::BTreeSet;

use neno_client_core::config::{CheckContext, Config, Font, Severity};

fn parse(text: &str) -> Config {
    match Config::parse(text, &CheckContext::default()) {
        Ok(parsed) => {
            assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
            parsed.config
        }
        Err(invalid) => panic!("invalid config: {invalid:?}"),
    }
}

/// Every problem in `text` as `(line, message)`; panics if it is valid.
fn problems(text: &str) -> Vec<(usize, String)> {
    let invalid =
        Config::parse(text, &CheckContext::default()).expect_err("the config should be invalid");
    invalid
        .diagnostics
        .iter()
        .map(|problem| {
            (
                problem.location.expect("a line").line,
                problem.message.clone(),
            )
        })
        .collect()
}

#[test]
fn the_font_family_and_size_are_read() {
    let config = parse("[font]\nfamily = \"DejaVu Sans Mono\"\nsize = 13.5\n");

    assert_eq!(
        config.font,
        Font {
            family: Some("DejaVu Sans Mono".into()),
            size: Some(13.5),
        }
    );
}

#[test]
fn a_whole_number_is_a_size_too() {
    assert_eq!(parse("[font]\nsize = 14\n").font.size, Some(14.0));
}

#[test]
fn without_a_font_table_neno_uses_its_own_font_at_its_own_size() {
    assert_eq!(parse("").font, Font::default());
    assert_eq!(
        Font::default(),
        Font {
            family: None,
            size: None
        }
    );
}

#[test]
fn bad_font_settings_are_errors_with_their_lines() {
    let problems = problems(
        r#"[font]
family = " Fira Code"
size = 200
weight = "bold"
"#,
    );

    let lines: Vec<usize> = problems.iter().map(|(line, _)| *line).collect();
    assert_eq!(lines, [2, 3, 4], "{problems:?}");
    assert_eq!(
        problems[0].1,
        "font.family: a font family can't start or end with a space"
    );
    assert_eq!(
        problems[1].1,
        "font.size: invalid value: integer `200`, expected a size in points from 4 to 144"
    );
    assert!(
        problems[2]
            .1
            .starts_with("font.weight: unknown field `weight`, expected `family` or `size`"),
        "{problems:?}"
    );
}

#[test]
fn a_size_must_be_a_number_of_points_in_range() {
    for (text, found) in [
        ("size = 3.5", "floating point `3.5`"),
        ("size = 0", "integer `0`"),
        ("size = -12", "integer `-12`"),
        ("size = nan", "floating point `NaN`"),
        ("size = \"12pt\"", "string \"12pt\""),
    ] {
        let problems = problems(&format!("[font]\n{text}\n"));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].0, 2);
        assert!(
            problems[0].1.starts_with("font.size: invalid "),
            "{problems:?}"
        );
        assert!(problems[0].1.contains(found), "{problems:?}");
        assert!(
            problems[0]
                .1
                .ends_with("expected a size in points from 4 to 144"),
            "{problems:?}"
        );
    }
    assert_eq!(parse("[font]\nsize = 4\n").font.size, Some(4.0));
    assert_eq!(parse("[font]\nsize = 144.0\n").font.size, Some(144.0));
}

#[test]
fn an_empty_family_is_an_error() {
    let problems = problems("[font]\nfamily = \"\"\n");

    assert_eq!(
        problems,
        [(
            2,
            "font.family: the font family is empty: leave `family` out for neno's own font"
                .to_owned()
        )]
    );
}

/// What `neno config check` knows: the font families installed here.
fn with_families(families: &[&str]) -> CheckContext {
    CheckContext {
        font_families: Some(
            families
                .iter()
                .map(|f| f.to_string())
                .collect::<BTreeSet<_>>(),
        ),
        ..CheckContext::default()
    }
}

#[test]
fn a_family_that_is_not_installed_is_a_warning() {
    let context = with_families(&["DejaVu Sans Mono", "JetBrainsMono Nerd Font Mono"]);

    let parsed = Config::parse("[font]\nsize = 13\nfamily = \"Fira Code\"\n", &context)
        .expect("a missing font doesn't make the file invalid");

    assert_eq!(parsed.config.font.family.as_deref(), Some("Fira Code"));
    assert_eq!(parsed.warnings.len(), 1, "{:?}", parsed.warnings);
    let warning = &parsed.warnings[0];
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(
        warning.location.map(|at| (at.line, at.column)),
        Some((3, 10))
    );
    assert_eq!(
        warning.message,
        "font.family: no font family \"Fira Code\" is installed, so neno uses its own \
         font, JetBrainsMono Nerd Font Mono (`neno config fonts` lists the families it finds)"
    );
}

#[test]
fn installed_families_match_without_regard_to_case() {
    let context = with_families(&["DejaVu Sans Mono"]);

    let parsed = Config::parse("[font]\nfamily = \"dejavu sans mono\"\n", &context).unwrap();

    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
}

#[test]
fn without_a_list_of_installed_fonts_the_family_is_not_checked() {
    assert_eq!(CheckContext::default().font_families, None);
    assert_eq!(CheckContext::for_current_user().font_families, None);
    assert_eq!(
        parse("[font]\nfamily = \"Fira Code\"\n")
            .font
            .family
            .as_deref(),
        Some("Fira Code")
    );
}
