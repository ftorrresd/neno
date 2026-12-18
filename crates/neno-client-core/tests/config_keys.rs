//! The config file's `[keys]` table (command-palette spec, ADR 0016): the
//! key bindings `Config::parse` gives, and the problems it reports with
//! line numbers. The same checks run in `neno config check`
//! (`crates/neno/tests/config_cli.rs`).

use neno_client_core::config::{CheckContext, Config, Diagnostic, Severity};
use neno_commands::{Key, KeyCombo, KeyEvent, Modifiers, NamedKey};

fn parse(text: &str) -> Config {
    match Config::parse(text, &CheckContext::default()) {
        Ok(parsed) => {
            assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
            parsed.config
        }
        Err(invalid) => panic!("invalid config: {invalid:?}"),
    }
}

/// The problems of a file that must be invalid, as `(line, column,
/// message)`.
fn errors(text: &str) -> Vec<(usize, usize, String)> {
    match Config::parse(text, &CheckContext::default()) {
        Ok(parsed) => panic!("accepted: {parsed:?}"),
        Err(invalid) => invalid.diagnostics.iter().map(located).collect(),
    }
}

fn located(diagnostic: &Diagnostic) -> (usize, usize, String) {
    let location = diagnostic.location.expect("a line");
    (location.line, location.column, diagnostic.message.clone())
}

fn key(text: &str) -> KeyCombo {
    text.parse().unwrap()
}

fn press(modifiers: Modifiers, key: Key) -> KeyEvent {
    KeyEvent::new(modifiers, key)
}

#[test]
fn without_a_keys_table_every_command_has_its_default_keys() {
    let bindings = parse("").key_bindings();

    assert_eq!(bindings.keys("palette.open"), [key("Ctrl+Shift+P")]);
    assert_eq!(bindings.keys("tab.next"), [key("Ctrl+PageDown")]);
    assert_eq!(
        bindings
            .command_for(&press(Modifiers::CTRL, Key::Char('p')))
            .map(|id| id.as_str()),
        None,
        "Ctrl+P is left to programs in the terminal"
    );
}

#[test]
fn the_keys_table_replaces_a_commands_default_keys() {
    let config = parse(
        r#"
[keys]
"palette.open" = "Ctrl+P"
tab.next = ["Ctrl+Tab", "Alt+Right"]
"#,
    );
    let bindings = config.key_bindings();

    assert_eq!(bindings.keys("palette.open"), [key("Ctrl+P")]);
    assert_eq!(
        bindings.keys("tab.next"),
        [key("Ctrl+Tab"), key("Alt+Right")]
    );
    assert_eq!(bindings.shown_key("tab.next"), Some(key("Ctrl+Tab")));
    assert_eq!(
        bindings
            .command_for(&press(Modifiers::CTRL, Key::Char('p')))
            .map(|id| id.as_str()),
        Some("palette.open")
    );
    // The default no longer runs it.
    assert_eq!(
        bindings.command_for(&press(Modifiers::CTRL | Modifiers::SHIFT, Key::Char('p'))),
        None
    );
    // Commands the table doesn't list keep their defaults.
    assert_eq!(bindings.keys("tab.new"), [key("Ctrl+Shift+T")]);
}

#[test]
fn an_empty_list_unbinds_a_command() {
    let bindings = parse("[keys]\n\"tab.new\" = []\n").key_bindings();

    assert_eq!(bindings.keys("tab.new"), []);
    assert_eq!(
        bindings.command_for(&press(Modifiers::CTRL | Modifiers::SHIFT, Key::Char('t'))),
        None
    );
}

#[test]
fn a_recipes_command_can_have_a_key() {
    let config = parse(
        r#"
[hosts.dev]

[recipes.api]
host = "dev"
[[recipes.api.tabs]]
name = "server"

[keys]
"recipe.open.api" = "Ctrl+Shift+1"
"#,
    );

    assert!(config.commands().get("recipe.open.api").is_some());
    assert_eq!(
        config.key_bindings().keys("recipe.open.api"),
        [key("Ctrl+Shift+1")]
    );
}

#[test]
fn a_named_key_matches_its_key_press() {
    let bindings = parse("[keys]\n\"tab.close\" = \"Alt+F4\"\n").key_bindings();

    assert_eq!(
        bindings
            .command_for(&press(Modifiers::ALT, Key::Named(NamedKey::F(4))))
            .map(|id| id.as_str()),
        Some("tab.close")
    );
}

#[test]
fn an_unknown_command_id_is_reported_at_its_line() {
    let found = errors(
        "[keys]\n\"palette.open\" = \"Ctrl+P\"\n\"tab.nwe\" = \"Ctrl+Shift+T\"\nsession.zap = []\n",
    );

    assert_eq!(
        found,
        [
            (
                3,
                1,
                "keys.\"tab.nwe\": no command has this ID (did you mean `tab.new`?); \
                 `neno config schema` lists every command ID"
                    .to_owned()
            ),
            (
                4,
                1,
                "keys.session.zap: no command has this ID; \
                 `neno config schema` lists every command ID"
                    .to_owned()
            ),
        ]
    );
}

#[test]
fn a_key_bound_to_two_commands_is_reported() {
    let found = errors(
        "[keys]\n\"tab.close\" = [\"Ctrl+Shift+W\", \"Ctrl+Q\"]\n\"palette.open\" = \"Ctrl+Q\"\n",
    );

    assert_eq!(
        found,
        [(
            3,
            18,
            "keys.\"palette.open\": Ctrl+Q is bound to more than one command: \
             tab.close and palette.open; a key can run only one command"
                .to_owned()
        )]
    );
}

#[test]
fn a_key_that_is_another_commands_default_is_reported() {
    let found = errors("[keys]\n\"palette.open\" = [\"Ctrl+P\", \"Ctrl+Shift+T\"]\n");

    assert_eq!(
        found,
        [(
            2,
            29,
            "keys.\"palette.open\": Ctrl+Shift+T is bound to more than one command: \
             palette.open and tab.new (its default key; `\"tab.new\" = []` unbinds it); \
             a key can run only one command"
                .to_owned()
        )]
    );
}

#[test]
fn a_malformed_key_is_reported_at_the_key() {
    let found = errors(
        "[keys]\n\"tab.new\" = \"Ctrl+K Ctrl+S\"\n\"tab.close\" = [\"Ctrl+Shift+W\", \"Hyper+W\"]\n",
    );

    assert_eq!(
        found,
        [
            (
                2,
                13,
                "keys.\"tab.new\": \"Ctrl+K Ctrl+S\": a binding is a single key combination, \
                 such as \"Ctrl+Shift+P\"; chords aren't supported"
                    .to_owned()
            ),
            (
                3,
                32,
                "keys.\"tab.close\": \"Hyper+W\": \"Hyper\" isn't a key: use a single character \
                 or a key name such as PageUp, Enter or F5"
                    .to_owned()
            ),
        ]
    );
}

#[test]
fn a_command_listed_twice_is_reported_at_the_second() {
    let found = errors("[keys]\n\"tab.new\" = \"Alt+T\"\ntab.new = \"Alt+N\"\n");

    assert_eq!(
        found,
        [(
            3,
            1,
            "keys.tab.new: tab.new is in [keys] already, at line 2".to_owned()
        )]
    );
}

#[test]
fn a_value_that_isnt_a_key_is_reported() {
    let found = errors("[keys]\n\"tab.new\" = 5\n\"tab.close\" = \"Alt+W\"\n");

    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].0, found[0].1), (2, 13));
    assert!(
        found[0]
            .2
            .starts_with("keys.\"tab.new\": invalid type: integer `5`"),
        "{found:?}"
    );
}

#[test]
fn a_key_of_an_unknown_recipe_is_a_warning_and_does_nothing() {
    let parsed = Config::parse(
        "[keys]\n\"recipe.open.api\" = \"Ctrl+Shift+1\"\n",
        &CheckContext::default(),
    )
    .expect("a warning, not an error");
    let found: Vec<_> = parsed.warnings.iter().map(located).collect();

    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, 2, "{found:?}");
    assert!(
        found[0]
            .2
            .starts_with("keys.\"recipe.open.api\": there is no Recipe called api"),
        "{found:?}"
    );
    assert!(
        parsed
            .config
            .key_bindings()
            .keys("recipe.open.api")
            .is_empty()
    );
}

#[test]
fn problems_in_keys_are_errors_and_warnings_are_none() {
    let invalid =
        Config::parse("[keys]\n\"tab.nwe\" = []\n", &CheckContext::default()).expect_err("invalid");

    assert!(
        invalid
            .diagnostics
            .iter()
            .all(|problem| problem.severity == Severity::Error)
    );
}

#[test]
fn problems_under_a_keys_subtable_header_are_reported_at_their_line() {
    let found = errors("[keys.tab]\nnew = \"Alt+N\"\nnwe = \"Alt+M\"\n");

    assert_eq!(
        found,
        [(
            3,
            1,
            "keys.tab.nwe: no command has this ID (did you mean `tab.new`?); \
             `neno config schema` lists every command ID"
                .to_owned()
        )]
    );
}
