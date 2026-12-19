//! The command registry: every neno action as a command with a stable ID.

use neno_commands::{
    Availability, Command, CommandId, Condition, Context, DisabledReason, KeyCombo, ListItems,
    Prefill, Registry, RegistryError, TabContext, ValueStep, ids,
};

fn id(s: &str) -> CommandId {
    CommandId::new(s).unwrap_or_else(|e| panic!("{s:?} should be a valid ID: {e}"))
}

fn combo(s: &str) -> KeyCombo {
    s.parse().unwrap()
}

/// A connected Host's window with a focused Tab that holds Control.
fn in_tab() -> Context {
    Context {
        host_connected: true,
        tab: Some(TabContext::default()),
    }
}

fn shown(registry: &Registry, ctx: &Context) -> Vec<String> {
    registry
        .commands()
        .filter(|c| c.availability(ctx) != Availability::Hidden)
        .map(|c| c.id().to_string())
        .collect()
}

#[test]
fn every_action_of_the_specs_is_a_command_with_a_stable_id_and_title() {
    // From the MVP, command-palette, themes and recipes specs.
    let expected = [
        ("palette.open", "Show command palette"),
        ("tab.new", "New tab"),
        ("tab.close", "Close tab (Detach)"),
        ("tab.next", "Next tab"),
        ("tab.previous", "Previous tab"),
        ("host.choose", "Open host picker"),
        ("app.quit", "Quit neno"),
        ("clipboard.copy", "Copy"),
        ("clipboard.paste", "Paste"),
        ("session.rename", "Rename session"),
        ("session.terminate", "Terminate session"),
        ("session.take_control", "Take back Control"),
        ("session.move", "Move to {release}"),
        ("release.update", "Update neno-server"),
        ("transfer.upload", "Upload…"),
        ("transfer.download", "Download…"),
        ("theme.choose", "Theme…"),
        ("config.show_path", "Show config file location"),
        ("recipe.choose", "Open recipe…"),
        ("recipe.run_again", "Run Recipe commands again"),
    ];
    let registry = Registry::builtin();
    let actual: Vec<(String, String)> = registry
        .commands()
        .map(|c| (c.id().to_string(), c.title().to_owned()))
        .collect();
    let expected: Vec<(String, String)> = expected
        .iter()
        .map(|(i, t)| (i.to_string(), t.to_string()))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn the_ids_module_names_the_builtin_commands() {
    let registry = Registry::builtin();
    for name in [
        ids::PALETTE_OPEN,
        ids::TAB_NEW,
        ids::TAB_CLOSE,
        ids::TAB_NEXT,
        ids::TAB_PREVIOUS,
        ids::HOST_CHOOSE,
        ids::CLIPBOARD_COPY,
        ids::CLIPBOARD_PASTE,
        ids::SESSION_RENAME,
        ids::SESSION_TERMINATE,
        ids::SESSION_TAKE_CONTROL,
        ids::SESSION_MOVE,
        ids::RELEASE_UPDATE,
        ids::TRANSFER_UPLOAD,
        ids::TRANSFER_DOWNLOAD,
        ids::THEME_CHOOSE,
        ids::CONFIG_SHOW_PATH,
        ids::RECIPE_CHOOSE,
        ids::RECIPE_RUN_AGAIN,
    ] {
        assert_eq!(registry.get(name).map(|c| c.id().as_str()), Some(name));
    }
}

#[test]
fn default_keys_are_the_mvp_shortcuts_plus_ctrl_shift_p_for_the_palette() {
    let registry = Registry::builtin();
    let defaults: Vec<(String, Vec<String>)> = registry
        .commands()
        .filter(|c| !c.default_keys().is_empty())
        .map(|c| {
            let keys = c.default_keys().iter().map(|k| k.to_string()).collect();
            (c.id().to_string(), keys)
        })
        .collect();
    let expected = [
        ("palette.open", "Ctrl+Shift+P"),
        ("tab.new", "Ctrl+Shift+T"),
        ("tab.close", "Ctrl+Shift+W"),
        ("tab.next", "Ctrl+PageDown"),
        ("tab.previous", "Ctrl+PageUp"),
        ("host.choose", "Ctrl+Shift+H"),
        ("app.quit", "Ctrl+Shift+Q"),
        ("clipboard.copy", "Ctrl+Shift+C"),
        ("clipboard.paste", "Ctrl+Shift+V"),
    ];
    let expected: Vec<(String, Vec<String>)> = expected
        .iter()
        .map(|(i, k)| (i.to_string(), vec![k.to_string()]))
        .collect();
    assert_eq!(defaults, expected);
}

#[test]
fn no_default_takes_ctrl_p_or_another_key_terminal_programs_rely_on() {
    let registry = Registry::builtin();
    for command in registry.commands() {
        for key in command.default_keys() {
            let text = key.to_string();
            let ctrl_shift = text.starts_with("Ctrl+Shift+");
            let tab_switch = text == "Ctrl+PageUp" || text == "Ctrl+PageDown";
            assert!(
                ctrl_shift || tab_switch,
                "{} defaults to {text}",
                command.id()
            );
        }
    }
}

#[test]
fn take_back_control_is_offered_only_in_a_read_only_tab() {
    let registry = Registry::builtin();
    let take_back = registry.get(ids::SESSION_TAKE_CONTROL).unwrap();
    assert_eq!(take_back.availability(&in_tab()), Availability::Hidden);

    let read_only = Context {
        host_connected: true,
        tab: Some(TabContext {
            read_only: true,
            ..TabContext::default()
        }),
    };
    assert_eq!(take_back.availability(&read_only), Availability::Enabled);
}

#[test]
fn a_read_only_tab_hides_commands_that_need_control_and_keeps_the_rest() {
    let registry = Registry::builtin();
    let read_only = Context {
        host_connected: true,
        tab: Some(TabContext {
            read_only: true,
            ..TabContext::default()
        }),
    };
    let shown = shown(&registry, &read_only);
    assert!(!shown.contains(&"clipboard.paste".to_string()));
    for still in [
        "palette.open",
        "clipboard.copy",
        "session.rename",
        "theme.choose",
    ] {
        assert!(shown.contains(&still.to_string()), "{still} in {shown:?}");
    }
}

#[test]
fn move_is_offered_only_for_a_session_on_an_older_release_and_names_the_release() {
    let registry = Registry::builtin();
    let move_cmd = registry.get(ids::SESSION_MOVE).unwrap();
    assert_eq!(move_cmd.availability(&in_tab()), Availability::Hidden);

    let older = Context {
        host_connected: true,
        tab: Some(TabContext {
            move_to: Some("0.4.0".into()),
            ..TabContext::default()
        }),
    };
    assert_eq!(move_cmd.availability(&older), Availability::Enabled);
    assert_eq!(move_cmd.title_in(&older), "Move to 0.4.0");
}

#[test]
fn run_recipe_commands_again_needs_a_recipe_tab_with_control() {
    let registry = Registry::builtin();
    let again = registry.get(ids::RECIPE_RUN_AGAIN).unwrap();
    assert_eq!(again.availability(&in_tab()), Availability::Hidden);

    let mut recipe_tab = TabContext {
        recipe_tab: true,
        ..TabContext::default()
    };
    let ctx = Context {
        host_connected: true,
        tab: Some(recipe_tab.clone()),
    };
    assert_eq!(again.availability(&ctx), Availability::Enabled);

    let disconnected = Context {
        host_connected: false,
        tab: Some(recipe_tab.clone()),
    };
    assert_eq!(
        again.availability(&disconnected),
        Availability::Disabled(DisabledReason::HostNotConnected),
        "shown, but disabled while the Host is disconnected"
    );

    recipe_tab.read_only = true;
    let ctx = Context {
        host_connected: true,
        tab: Some(recipe_tab),
    };
    assert_eq!(again.availability(&ctx), Availability::Hidden);
}

#[test]
fn without_a_tab_tab_commands_are_hidden() {
    let registry = Registry::builtin();
    let no_tab = Context {
        host_connected: true,
        tab: None,
    };
    let shown = shown(&registry, &no_tab);
    for hidden in ["tab.close", "tab.next", "clipboard.copy", "session.rename"] {
        assert!(
            !shown.contains(&hidden.to_string()),
            "{hidden} in {shown:?}"
        );
    }
    for kept in ["palette.open", "tab.new", "host.choose", "theme.choose"] {
        assert!(
            shown.contains(&kept.to_string()),
            "{kept} missing from {shown:?}"
        );
    }
}

#[test]
fn while_the_host_is_not_connected_its_commands_are_disabled_and_local_ones_work() {
    let registry = Registry::builtin();
    let disconnected = Context {
        host_connected: false,
        tab: Some(TabContext::default()),
    };
    let disabled = Availability::Disabled(DisabledReason::HostNotConnected);
    for needs_host in [
        "tab.new",
        "session.rename",
        "session.terminate",
        "release.update",
        "transfer.upload",
    ] {
        let command = registry.get(needs_host).unwrap();
        assert_eq!(
            command.availability(&disconnected),
            disabled,
            "{needs_host}"
        );
    }
    for local in [
        "theme.choose",
        "host.choose",
        "config.show_path",
        "palette.open",
    ] {
        let command = registry.get(local).unwrap();
        assert_eq!(
            command.availability(&disconnected),
            Availability::Enabled,
            "{local}"
        );
    }
    assert_eq!(
        DisabledReason::HostNotConnected.to_string(),
        "Host not connected"
    );
}

#[test]
fn rename_fills_in_the_current_session_name() {
    let registry = Registry::builtin();
    let rename = registry.get(ids::SESSION_RENAME).unwrap();
    let ctx = Context {
        host_connected: true,
        tab: Some(TabContext {
            session_name: Some("build".into()),
            ..TabContext::default()
        }),
    };
    let step = rename.value_step().expect("Rename asks for a name");
    assert!(matches!(
        step,
        ValueStep::Text {
            prefill: Prefill::SessionName,
            ..
        }
    ));
    assert_eq!(step.initial_text(&ctx), "build");
    assert_eq!(step.initial_text(&in_tab()), "");
}

#[test]
fn commands_that_need_a_value_continue_in_a_text_or_list_step() {
    let registry = Registry::builtin();
    let step = |name: &str| registry.get(name).unwrap().value_step().cloned();
    assert!(matches!(
        step("transfer.upload"),
        Some(ValueStep::Text { .. })
    ));
    assert!(matches!(
        step("transfer.download"),
        Some(ValueStep::Text { .. })
    ));
    assert_eq!(
        step("theme.choose"),
        Some(ValueStep::List {
            items: ListItems::Themes,
            preview: true
        })
    );
    assert_eq!(
        step("recipe.choose"),
        Some(ValueStep::List {
            items: ListItems::Recipes,
            preview: false
        })
    );
    assert_eq!(step("tab.new"), None);
}

#[test]
fn a_renamed_command_is_found_under_its_old_id() {
    let mut registry = Registry::new();
    registry
        .register(Command::new(id("session.end"), "End session").with_alias(id("session.kill")))
        .unwrap();

    let by_new = registry.lookup("session.end").unwrap();
    assert_eq!(by_new.command.id().as_str(), "session.end");
    assert!(!by_new.by_alias);

    let by_old = registry.lookup("session.kill").unwrap();
    assert_eq!(by_old.command.id().as_str(), "session.end");
    assert!(by_old.by_alias);

    assert!(
        registry.get("session.kill").is_none(),
        "get takes current IDs only"
    );
    assert!(registry.lookup("session.nope").is_none());
}

#[test]
fn ids_are_dotted_names() {
    for good in ["tab.new", "recipe.open.my-day_2", "a.b"] {
        assert!(CommandId::new(good).is_ok(), "{good}");
    }
    for bad in [
        "",
        "tab",
        "tab.",
        ".tab",
        "tab..new",
        "tab.new tab",
        "tab/new",
        "tåb.new",
    ] {
        assert!(CommandId::new(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn registering_rejects_taken_ids_aliases_and_default_keys() {
    let mut registry = Registry::new();
    registry
        .register(
            Command::new(id("tab.new"), "New tab")
                .with_alias(id("tab.create"))
                .with_default_key(combo("Ctrl+Shift+T")),
        )
        .unwrap();

    assert_eq!(
        registry.register(Command::new(id("tab.new"), "Again")),
        Err(RegistryError::IdTaken(id("tab.new")))
    );
    assert_eq!(
        registry.register(Command::new(id("tab.create"), "Again")),
        Err(RegistryError::IdTaken(id("tab.create")))
    );
    assert_eq!(
        registry.register(Command::new(id("tab.other"), "Other").with_alias(id("tab.new"))),
        Err(RegistryError::IdTaken(id("tab.new")))
    );
    assert_eq!(
        registry.register(
            Command::new(id("tab.other"), "Other").with_default_key(combo("ctrl+shift+t"))
        ),
        Err(RegistryError::DefaultKeyTaken {
            key: combo("Ctrl+Shift+T"),
            by: id("tab.new")
        })
    );
    // A rejected command leaves the registry unchanged.
    assert!(registry.get("tab.other").is_none());
    assert_eq!(registry.commands().count(), 1);
}

#[test]
fn a_recipe_becomes_an_open_recipe_command() {
    let mut registry = Registry::builtin();
    registry
        .register(Command::open_recipe("my-day").unwrap())
        .unwrap();
    let command = registry.get("recipe.open.my-day").unwrap();
    assert_eq!(command.title(), "Open recipe my-day");
    assert!(!command.needs_host(), "a Recipe can span several Hosts");
    assert!(command.default_keys().is_empty());
    assert!(Command::open_recipe("my day").is_err());
}

#[test]
fn conditions_are_data() {
    let registry = Registry::builtin();
    let conditions = |name: &str| registry.get(name).unwrap().conditions().to_vec();
    assert_eq!(conditions("palette.open"), vec![]);
    assert_eq!(conditions("tab.close"), vec![Condition::InTab]);
    assert_eq!(
        conditions("session.take_control"),
        vec![Condition::ReadOnlyTab]
    );
    assert_eq!(
        conditions("recipe.run_again"),
        vec![Condition::RecipeTab, Condition::HasControl]
    );
}
