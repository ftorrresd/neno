//! The `[keys]` table and where each key goes: a command, the palette, or
//! the program in the terminal.

use neno_commands::{
    Command, CommandId, Key, KeyBindings, KeyCombo, KeyEvent, KeyParseError, KeyRoute, KeysProblem,
    KeysTable, Modifiers, NamedKey, PaletteKey, Registry,
};
use serde::Deserialize;

/// The part of the config file these tests need.
#[derive(Deserialize)]
struct ConfigFile {
    #[serde(default)]
    keys: KeysTable,
}

fn keys_table(toml_text: &str) -> KeysTable {
    toml::from_str::<ConfigFile>(toml_text)
        .unwrap_or_else(|e| panic!("config should parse: {e}"))
        .keys
}

fn id(s: &str) -> CommandId {
    CommandId::new(s).unwrap()
}

fn combo(s: &str) -> KeyCombo {
    s.parse().unwrap()
}

/// The key event for a written combination, as the platform layer would
/// report it (the letter in upper case, as winit does with Shift held).
fn press(s: &str) -> KeyEvent {
    let c = combo(s);
    let key = match c.key() {
        Key::Char(ch) => Key::Char(ch.to_ascii_uppercase()),
        named => named,
    };
    KeyEvent::new(c.modifiers(), key)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(Modifiers::CTRL, Key::Char(c))
}

fn command(route: KeyRoute) -> Option<String> {
    match route {
        KeyRoute::Command(id) => Some(id.to_string()),
        _ => None,
    }
}

/// Bindings from a config file, which must have no errors.
fn bindings(registry: &Registry, toml_text: &str) -> KeyBindings {
    let mut bindings = KeyBindings::defaults(registry);
    let problems = bindings.apply(registry, &keys_table(toml_text));
    assert!(
        problems.iter().all(|p| !p.is_error()),
        "unexpected errors: {problems:?}"
    );
    bindings
}

#[test]
fn by_default_ctrl_shift_p_opens_the_palette_and_ctrl_p_reaches_the_terminal() {
    let registry = Registry::builtin();
    let bindings = KeyBindings::defaults(&registry);
    assert_eq!(
        command(bindings.route(&press("Ctrl+Shift+P"), false)).as_deref(),
        Some("palette.open")
    );
    assert_eq!(bindings.route(&ctrl('p'), false), KeyRoute::Terminal);
    assert_eq!(bindings.route(&ctrl('v'), false), KeyRoute::Terminal);
    assert_eq!(
        bindings.route(&KeyEvent::new(Modifiers::NONE, Key::Char('a')), false),
        KeyRoute::Terminal
    );
}

#[test]
fn every_default_shortcut_runs_its_command() {
    let registry = Registry::builtin();
    let bindings = KeyBindings::defaults(&registry);
    for (key, expected) in [
        ("Ctrl+Shift+T", "tab.new"),
        ("Ctrl+Shift+W", "tab.close"),
        ("Ctrl+PageDown", "tab.next"),
        ("Ctrl+PageUp", "tab.previous"),
        ("Ctrl+Shift+H", "host.choose"),
        ("Ctrl+Shift+C", "clipboard.copy"),
        ("Ctrl+Shift+V", "clipboard.paste"),
    ] {
        assert_eq!(
            command(bindings.route(&press(key), false)).as_deref(),
            Some(expected),
            "{key}"
        );
    }
}

#[test]
fn one_line_binds_the_palette_to_ctrl_p_instead() {
    let registry = Registry::builtin();
    let bindings = bindings(
        &registry,
        r#"
        [keys]
        "palette.open" = "Ctrl+P"
        "#,
    );
    assert_eq!(
        command(bindings.route(&ctrl('p'), false)).as_deref(),
        Some("palette.open")
    );
    assert_eq!(
        bindings.route(&press("Ctrl+Shift+P"), false),
        KeyRoute::Terminal
    );
    assert_eq!(bindings.shown_key("palette.open"), Some(combo("Ctrl+P")));
}

#[test]
fn dotted_ids_may_be_written_without_quotes() {
    // In TOML, `palette.open = ...` is a nested table; it means the same.
    let mut registry = Registry::builtin();
    registry
        .register(Command::open_recipe("my-day").unwrap())
        .unwrap();
    let bindings = bindings(
        &registry,
        r#"
        [keys]
        palette.open = "Ctrl+P"
        recipe.open.my-day = "Ctrl+Shift+1"
        "#,
    );
    assert_eq!(
        command(bindings.route(&ctrl('p'), false)).as_deref(),
        Some("palette.open")
    );
    assert_eq!(
        command(bindings.route(&press("Ctrl+Shift+1"), false)).as_deref(),
        Some("recipe.open.my-day")
    );
}

#[test]
fn a_command_can_have_several_keys_and_shows_the_first() {
    let registry = Registry::builtin();
    let bindings = bindings(
        &registry,
        r#"
        [keys]
        "tab.new" = ["Ctrl+Alt+T", "Ctrl+Shift+T"]
        "#,
    );
    for key in ["Ctrl+Alt+T", "Ctrl+Shift+T"] {
        assert_eq!(
            command(bindings.route(&press(key), false)).as_deref(),
            Some("tab.new"),
            "{key}"
        );
    }
    assert_eq!(
        bindings.keys("tab.new"),
        &[combo("Ctrl+Alt+T"), combo("Ctrl+Shift+T")]
    );
    assert_eq!(bindings.shown_key("tab.new"), Some(combo("Ctrl+Alt+T")));
}

#[test]
fn an_empty_list_unbinds_a_command_and_frees_its_key_for_the_terminal() {
    let registry = Registry::builtin();
    let bindings = bindings(
        &registry,
        r#"
        [keys]
        "clipboard.copy" = []
        "#,
    );
    assert_eq!(
        bindings.route(&press("Ctrl+Shift+C"), false),
        KeyRoute::Terminal
    );
    assert_eq!(bindings.shown_key("clipboard.copy"), None);
    // Other defaults are untouched.
    assert_eq!(
        command(bindings.route(&press("Ctrl+Shift+V"), false)).as_deref(),
        Some("clipboard.paste")
    );
}

#[test]
fn commands_without_a_default_can_be_bound() {
    let registry = Registry::builtin();
    let bindings = bindings(
        &registry,
        r#"
        [keys]
        "session.terminate" = "Ctrl+Shift+F4"
        "#,
    );
    assert_eq!(
        command(bindings.route(&press("Ctrl+Shift+F4"), false)).as_deref(),
        Some("session.terminate")
    );
    assert_eq!(
        KeyBindings::defaults(&registry).shown_key("session.terminate"),
        None
    );
}

#[test]
fn a_key_bound_to_two_commands_is_a_conflict() {
    let registry = Registry::builtin();
    // tab.new takes the palette's default key, which the palette still has.
    let table = keys_table(
        r#"
        [keys]
        "tab.new" = "ctrl+shift+p"
        "#,
    );
    assert_eq!(
        table.check(&registry),
        vec![KeysProblem::Conflict {
            key: combo("Ctrl+Shift+P"),
            commands: vec![id("palette.open"), id("tab.new")],
        }]
    );
    assert_eq!(
        table.check(&registry)[0].to_string(),
        "Ctrl+Shift+P is bound to more than one command: palette.open and tab.new"
    );
}

#[test]
fn moving_a_key_from_one_command_to_another_is_no_conflict() {
    let registry = Registry::builtin();
    let table = keys_table(
        r#"
        [keys]
        "tab.new" = "Ctrl+Shift+P"
        "palette.open" = "Ctrl+P"
        "#,
    );
    assert_eq!(table.check(&registry), vec![]);
}

#[test]
fn unknown_ids_and_malformed_keys_are_reported() {
    let registry = Registry::builtin();
    let table = keys_table(
        r#"
        [keys]
        "tab.nwe" = "Ctrl+Alt+T"
        "tab.close" = ["Ctrl+Shift+W", "Ctrl+K Ctrl+W"]
        "#,
    );
    let problems = table.check(&registry);
    assert!(problems.contains(&KeysProblem::UnknownCommand {
        id: "tab.nwe".into()
    }));
    assert!(problems.contains(&KeysProblem::InvalidKey {
        command: "tab.close".into(),
        key: "Ctrl+K Ctrl+W".into(),
        error: KeyParseError::Chord,
    }));
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().all(KeysProblem::is_error));
}

#[test]
fn an_old_id_still_works_and_the_new_id_is_suggested() {
    let mut registry = Registry::new();
    registry
        .register(Command::new(id("session.end"), "End session").with_alias(id("session.kill")))
        .unwrap();
    let table = keys_table(
        r#"
        [keys]
        "session.kill" = "Ctrl+Shift+K"
        "#,
    );
    let problems = table.check(&registry);
    assert_eq!(
        problems,
        vec![KeysProblem::Alias {
            alias: "session.kill".into(),
            id: id("session.end"),
        }]
    );
    assert!(!problems[0].is_error(), "an alias is accepted");
    assert_eq!(
        problems[0].to_string(),
        "session.kill is an old ID of session.end: write session.end instead"
    );

    let mut bindings = KeyBindings::defaults(&registry);
    bindings.apply(&registry, &table);
    assert_eq!(
        command(bindings.route(&press("Ctrl+Shift+K"), false)).as_deref(),
        Some("session.end")
    );
}

#[test]
fn a_command_listed_twice_is_an_error() {
    let mut registry = Registry::new();
    registry
        .register(Command::new(id("session.end"), "End session").with_alias(id("session.kill")))
        .unwrap();
    let table = KeysTable::new()
        .bind("session.end", ["Ctrl+Shift+E"])
        .bind("session.kill", ["Ctrl+Shift+K"]);
    let problems = table.check(&registry);
    assert!(problems.contains(&KeysProblem::DuplicateCommand {
        id: id("session.end")
    }));
    assert!(problems.iter().any(KeysProblem::is_error));
}

#[test]
fn an_invalid_table_keeps_the_last_good_bindings() {
    let registry = Registry::builtin();
    let mut bindings = KeyBindings::defaults(&registry);

    let good = keys_table(
        r#"
        [keys]
        "palette.open" = "Ctrl+P"
        "#,
    );
    assert_eq!(bindings.apply(&registry, &good), vec![]);

    let broken = keys_table(
        r#"
        [keys]
        "palette.open" = "Ctrl+Shift+Space"
        "tab.new" = "Ctrl+Bogus"
        "#,
    );
    let problems = bindings.apply(&registry, &broken);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].is_error());
    assert_eq!(
        command(bindings.route(&ctrl('p'), false)).as_deref(),
        Some("palette.open"),
        "the last good bindings stay in effect"
    );
    assert_eq!(
        bindings.route(&press("Ctrl+Shift+Space"), false),
        KeyRoute::Terminal
    );
}

#[test]
fn a_value_that_is_not_a_key_or_a_list_of_keys_fails_to_load() {
    for text in [
        "[keys]\n\"tab.new\" = 5",
        "[keys]\n\"tab.new\" = [\"Ctrl+Alt+T\", 5]",
    ] {
        assert!(toml::from_str::<ConfigFile>(text).is_err(), "{text}");
    }
}

#[test]
fn while_the_palette_is_open_its_keys_win_and_nothing_reaches_the_terminal() {
    let registry = Registry::builtin();
    // Even with Ctrl+P bound to the palette, Ctrl+P moves up while it's open.
    let bindings = bindings(
        &registry,
        r#"
        [keys]
        "palette.open" = ["Ctrl+P", "Ctrl+Shift+P"]
        "#,
    );
    let named = |k| KeyEvent::new(Modifiers::NONE, Key::Named(k));
    let shift_tab = KeyEvent::new(Modifiers::SHIFT, Key::Named(NamedKey::Tab));
    for (event, expected) in [
        (named(NamedKey::Up), PaletteKey::Previous),
        (ctrl('p'), PaletteKey::Previous),
        (shift_tab, PaletteKey::Previous),
        (named(NamedKey::Down), PaletteKey::Next),
        (ctrl('n'), PaletteKey::Next),
        (named(NamedKey::Tab), PaletteKey::Next),
        (named(NamedKey::Enter), PaletteKey::Accept),
        (named(NamedKey::Escape), PaletteKey::Back),
    ] {
        assert_eq!(
            bindings.route(&event, true),
            KeyRoute::Palette(expected),
            "{event:?}"
        );
    }

    // Other bound keys still run their commands.
    assert_eq!(
        command(bindings.route(&press("Ctrl+Shift+T"), true)).as_deref(),
        Some("tab.new")
    );
    // Everything else belongs to the palette's search field.
    for event in [
        KeyEvent::new(Modifiers::NONE, Key::Char('t')),
        named(NamedKey::Backspace),
        ctrl('c'),
    ] {
        assert_eq!(
            bindings.route(&event, true),
            KeyRoute::PaletteField,
            "{event:?}"
        );
    }

    // Closed, the same keys go back to the terminal (or the palette command).
    assert_eq!(
        bindings.route(&named(NamedKey::Up), false),
        KeyRoute::Terminal
    );
    assert_eq!(
        command(bindings.route(&ctrl('p'), false)).as_deref(),
        Some("palette.open")
    );
}

#[test]
fn a_table_can_be_built_in_code() {
    let registry = Registry::builtin();
    let table = KeysTable::new().bind("palette.open", ["Ctrl+P"]);
    let mut bindings = KeyBindings::defaults(&registry);
    assert_eq!(bindings.apply(&registry, &table), vec![]);
    assert_eq!(
        bindings.command_for(&ctrl('p')).map(|c| c.as_str()),
        Some("palette.open")
    );
    assert_eq!(table, keys_table("[keys]\n\"palette.open\" = \"Ctrl+P\""));
}
