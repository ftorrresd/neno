//! The Theme settings in the config file: the top-level `theme`, which
//! names the default Theme, a Host's own `theme`, and `bold-is-bright`.
//! What `Config::parse` reads, and the problems it reports with line
//! numbers (the same checks `neno config check` runs).

use neno_client_core::config::{CheckContext, Config, Host};

fn parse(text: &str) -> Config {
    match Config::parse(text, &CheckContext::default()) {
        Ok(parsed) => {
            assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
            parsed.config
        }
        Err(invalid) => panic!("invalid config: {invalid:?}"),
    }
}

/// Every problem in `text` as `(line, message)`: the errors of an invalid
/// file, else the warnings.
fn problems(text: &str) -> Vec<(usize, String)> {
    let diagnostics = match Config::parse(text, &CheckContext::default()) {
        Ok(parsed) => parsed.warnings,
        Err(invalid) => invalid.diagnostics,
    };
    diagnostics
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
fn the_theme_names_a_bundled_theme() {
    let config = parse("theme = \"Catppuccin Latte\"\n");

    assert_eq!(config.theme.as_deref(), Some("Catppuccin Latte"));
}

#[test]
fn theme_names_compare_without_regard_to_case() {
    let config = parse("theme = \"dracula\"\n");

    assert_eq!(config.theme.as_deref(), Some("dracula"));
}

#[test]
fn without_a_theme_neno_uses_tokyo_night() {
    let config = parse("");

    assert_eq!(config.theme, None);
    assert_eq!(config.theme_name(), "Tokyo Night");
    assert_eq!(
        parse("theme = \"Nord\"\n").theme_name(),
        "Nord",
        "a Theme the file names"
    );
}

#[test]
fn a_theme_that_does_not_exist_is_a_warning_that_suggests_one() {
    let problems = problems("# colours\ntheme = \"Rose Pine Dawn\"\n");

    assert_eq!(
        problems,
        [(
            2,
            "theme: there is no Theme named \"Rose Pine Dawn\" (did you mean \
             \"Rosé Pine Dawn\"?), so Tokyo Night draws instead; `neno config schema` lists \
             the bundled Themes"
                .to_owned()
        )]
    );
}

#[test]
fn a_theme_far_from_every_name_gets_no_suggestion() {
    let problems = problems("theme = \"Zenburn\"\n");

    assert_eq!(
        problems,
        [(
            1,
            "theme: there is no Theme named \"Zenburn\", so Tokyo Night draws instead; \
             `neno config schema` lists the bundled Themes"
                .to_owned()
        )]
    );
}

#[test]
fn a_family_name_suggests_the_family_s_themes() {
    let problems = problems("theme = \"Kanagawa\"\n");

    assert_eq!(
        problems,
        [(
            1,
            "theme: there is no Theme named \"Kanagawa\" (did you mean \"Kanagawa Wave\", \
             \"Kanagawa Dragon\", \"Kanagawa Lotus\"?), so Tokyo Night draws instead; \
             `neno config schema` lists the bundled Themes"
                .to_owned()
        )]
    );
}

#[test]
fn an_empty_theme_is_an_error() {
    let problems = problems("theme = \"\"\n");

    assert_eq!(
        problems,
        [(
            1,
            "theme: the Theme name is empty: leave `theme` out for Tokyo Night".to_owned()
        )]
    );
}

#[test]
fn the_theme_is_a_string() {
    let problems = problems("theme = 7\n");

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].0, 1);
    assert!(
        problems[0]
            .1
            .starts_with("theme: invalid type: integer `7`"),
        "{problems:?}"
    );
}

#[test]
fn bold_text_keeps_its_colour_unless_bold_is_bright() {
    assert!(!parse("").bold_is_bright);
    assert!(!parse("bold-is-bright = false\n").bold_is_bright);
    assert!(parse("bold-is-bright = true\n").bold_is_bright);

    let problems = problems("bold-is-bright = \"yes\"\n");
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0]
            .1
            .starts_with("bold-is-bright: invalid type: string \"yes\", expected a boolean"),
        "{problems:?}"
    );
}

#[test]
fn the_theme_settings_sit_beside_hosts() {
    let config = parse(
        "theme = \"Gruvbox Dark Hard\"\nbold-is-bright = true\n\n[hosts.dev]\naddress = \"10.0.0.7\"\n",
    );

    assert_eq!(config.theme.as_deref(), Some("Gruvbox Dark Hard"));
    assert!(config.bold_is_bright);
    assert_eq!(config.hosts.len(), 1);
}

/// A context that knows the Themes of a themes folder holding `files`.
fn with_themes(files: &[(&str, &str)]) -> (tempfile::TempDir, CheckContext) {
    let dir = tempfile::tempdir().unwrap();
    for (name, contents) in files {
        std::fs::write(dir.path().join(name), contents).unwrap();
    }
    let context = CheckContext::default().with_themes_folder(dir.path());
    (dir, context)
}

#[test]
fn the_theme_can_name_a_theme_of_the_themes_folder_in_any_case() {
    let (_dir, context) = with_themes(&[
        (
            "Prod Red.toml",
            "background = \"#300000\"\nforeground = \"#ffffff\"\n",
        ),
        ("Night Owl", "background = #011627\nforeground = #d6deeb\n"),
    ]);

    for name in ["Prod Red", "prod red", "night owl"] {
        let text = format!("theme = \"{name}\"\n");
        let parsed = Config::parse(&text, &context).expect("a user Theme");
        assert_eq!(parsed.config.theme.as_deref(), Some(name));
    }
    let parsed = Config::parse("theme = \"Prod Red.toml\"\n", &context).unwrap();
    assert_eq!(
        (parsed.config.theme, parsed.warnings.len()),
        (None, 1),
        "a TOML Theme is named without its extension"
    );
}

#[test]
fn a_theme_file_with_errors_still_names_its_theme() {
    // The Theme file's own errors are reported for that file; the config
    // file naming it is not wrong.
    let (_dir, context) = with_themes(&[("Mine.toml", "background = \"red\"\n")]);

    assert!(Config::parse("theme = \"Mine\"\n", &context).is_ok());
}

#[test]
fn a_misspelt_user_theme_is_suggested() {
    let (_dir, context) = with_themes(&[(
        "Prod Red.toml",
        "background = \"#300000\"\nforeground = \"#ffffff\"\n",
    )]);

    let parsed = Config::parse("theme = \"Prod Rex\"\n", &context).expect("a warning");
    assert_eq!(parsed.config.theme, None, "the default Theme draws");
    assert_eq!(
        parsed.warnings[0].message,
        "theme: there is no Theme named \"Prod Rex\" (did you mean \"Prod Red\"?), so \
         Tokyo Night draws instead; `neno config schema` lists the bundled Themes, and the \
         themes folder holds yours"
    );
}

#[test]
fn a_host_with_its_own_theme_uses_it_and_the_others_use_the_default() {
    let config = parse(
        "theme = \"Nord\"\n\n[hosts.prod]\naddress = \"10.0.0.9\"\ntheme = \"Dracula\"\n\n[hosts.dev]\n",
    );

    assert_eq!(
        config.host("prod").unwrap().theme.as_deref(),
        Some("Dracula")
    );
    assert_eq!(config.host("dev").unwrap().theme, None);
    assert_eq!(config.theme_name_for("prod"), "Dracula");
    assert_eq!(config.theme_name_for("dev"), "Nord");
    assert_eq!(
        config.theme_name_for("staging"),
        "Nord",
        "a Host without an entry"
    );
    assert_eq!(parse("[hosts.dev]\n").theme_name_for("dev"), "Tokyo Night");
}

#[test]
fn an_entry_can_hold_just_an_ssh_config_alias_and_its_theme() {
    let config = parse("[hosts.prod]\ntheme = \"Catppuccin Latte\"\n");

    let prod = config.host("prod").unwrap();
    assert_eq!(prod.theme.as_deref(), Some("Catppuccin Latte"));
    assert_eq!(
        prod.destination(),
        Host::alias("prod").destination(),
        "connects as the alias says"
    );
    assert_eq!(config.theme_name_for("prod"), "Catppuccin Latte");
}

#[test]
fn a_host_theme_that_does_not_exist_is_a_warning_at_the_host() {
    let misspelt = problems("[hosts.prod]\naddress = \"10.0.0.9\"\ntheme = \"Draculla\"\n");

    assert_eq!(
        misspelt,
        [(
            3,
            "hosts.prod.theme: there is no Theme named \"Draculla\" (did you mean \
             \"Dracula\"?), so the default Theme draws instead; `neno config schema` \
             lists the bundled Themes"
                .to_owned()
        )]
    );

    let empty = problems("[hosts.prod]\ntheme = \"\"\n");
    assert_eq!(
        empty,
        [(
            2,
            "hosts.prod.theme: the Theme name is empty: leave `theme` out for the default \
             Theme"
                .to_owned()
        )]
    );
}
