//! Palette search: fuzzy matching, ranking, grouping by kind, and the recent
//! list.

use neno_commands::{
    Candidate, Context, DisabledReason, ItemKey, ItemKind, KeyBindings, KeysTable, RECENT_CAPACITY,
    RecentItems, Registry, TabContext, fuzzy_match, search,
};
use serde::{Deserialize, Serialize};

fn command(id: &str, title: &str) -> Candidate {
    Candidate::new(ItemKey::command(id), title)
}

/// Titles of the hits, best first.
fn titles(query: &str, candidates: &[Candidate], recent: &RecentItems) -> Vec<String> {
    search(query, candidates, recent)
        .iter()
        .map(|hit| candidates[hit.index].title().to_owned())
        .collect()
}

#[test]
fn trm_finds_terminate_session() {
    let found = fuzzy_match("trm", "Terminate session").expect("trm matches");
    // T, r, m of "Terminate".
    assert_eq!(found.positions, vec![0, 2, 3]);
}

#[test]
fn letters_must_all_appear_in_order() {
    assert!(fuzzy_match("mrt", "Terminate session").is_none());
    assert!(fuzzy_match("trmx", "Terminate session").is_none());
    assert!(fuzzy_match("terminate sessions", "Terminate session").is_none());
}

#[test]
fn matching_ignores_case_and_spaces_in_the_query() {
    assert!(fuzzy_match("TERM SES", "Terminate session").is_some());
    assert!(fuzzy_match("renamesession", "Rename session").is_some());
}

#[test]
fn matching_ignores_accents_either_way() {
    let found = fuzzy_match("rose pine", "Rosé Pine Dawn").expect("rose finds Rosé");
    // The é is two bytes.
    assert_eq!(found.positions, vec![0, 1, 2, 3, 6, 7, 8, 9]);
    assert!(fuzzy_match("frappe", "Catppuccin Frappé").is_some());
    assert!(fuzzy_match("ROSÉ", "Rose").is_some());
}

#[test]
fn an_empty_query_matches_everything() {
    let found = fuzzy_match("", "Copy").unwrap();
    assert_eq!(found.positions, Vec::<usize>::new());
    assert_eq!(found.score, 0);
}

#[test]
fn positions_are_byte_offsets_in_the_text() {
    let found = fuzzy_match("ab", "…ab").unwrap();
    assert_eq!(found.positions, vec![3, 4]);
}

#[test]
fn matches_at_word_starts_rank_above_matches_inside_words() {
    let candidates = [
        command("x.transfers", "Transfers"),
        command("session.rename", "Rename session"),
    ];
    assert_eq!(
        titles("rs", &candidates, &RecentItems::new()),
        ["Rename session", "Transfers"]
    );
}

#[test]
fn consecutive_letters_rank_above_scattered_ones() {
    // Both start at a word start; "New" continues without a gap, while
    // "Next window" jumps to another word start for the w.
    let candidates = [
        command("x.next_window", "Next window"),
        command("tab.new", "New tab"),
    ];
    assert_eq!(
        titles("new", &candidates, &RecentItems::new()),
        ["New tab", "Next window"]
    );
    let candidates = [
        command("x.clear", "Clear output"),
        command("clipboard.copy", "Copy"),
    ];
    assert_eq!(
        titles("cop", &candidates, &RecentItems::new()),
        ["Copy", "Clear output"]
    );
}

#[test]
fn equally_good_matches_keep_the_given_order() {
    let candidates = [
        command("tab.new", "New tab"),
        command("tab.next", "Next tab"),
        command("tab.previous", "Previous tab"),
    ];
    assert_eq!(
        titles("tab", &candidates, &RecentItems::new()),
        ["New tab", "Next tab", "Previous tab"]
    );
}

#[test]
fn with_an_empty_query_recent_items_come_first_most_recent_first() {
    let candidates = [
        command("tab.new", "New tab"),
        command("tab.close", "Close tab (Detach)"),
        command("theme.choose", "Theme…"),
        command("clipboard.copy", "Copy"),
    ];
    let mut recent = RecentItems::new();
    recent.record(ItemKey::command("clipboard.copy"));
    recent.record(ItemKey::command("theme.choose"));
    assert_eq!(
        titles("", &candidates, &recent),
        ["Theme…", "Copy", "New tab", "Close tab (Detach)"]
    );
}

#[test]
fn a_recent_item_ranks_first_among_similar_matches() {
    let candidates = [
        command("tab.next", "Next tab"),
        command("tab.previous", "Previous tab"),
    ];
    let mut recent = RecentItems::new();
    recent.record(ItemKey::command("tab.previous"));
    assert_eq!(
        titles("tab", &candidates, &recent),
        ["Previous tab", "Next tab"]
    );
}

#[test]
fn the_recent_boost_does_not_bury_a_much_better_match() {
    let candidates = [
        command("session.terminate", "Terminate session"),
        command("session.rename", "Rename session"),
    ];
    let mut recent = RecentItems::new();
    recent.record(ItemKey::command("session.terminate"));
    assert_eq!(
        titles("ren", &candidates, &recent),
        ["Rename session", "Terminate session"]
    );
}

#[test]
fn results_are_grouped_by_kind_commands_first() {
    let candidates = [
        Candidate::new(ItemKey::new(ItemKind::Host, "build-box"), "build-box"),
        Candidate::new(ItemKey::new(ItemKind::Session, "dev/7"), "build"),
        Candidate::new(ItemKey::new(ItemKind::Tab, "dev/3"), "build log"),
        command("x.rebuild", "Rebuild index"),
    ];
    let kinds: Vec<ItemKind> = search("build", &candidates, &RecentItems::new())
        .iter()
        .map(|hit| candidates[hit.index].key().kind)
        .collect();
    assert_eq!(
        kinds,
        [
            ItemKind::Command,
            ItemKind::Tab,
            ItemKind::Session,
            ItemKind::Host
        ]
    );
}

#[test]
fn an_item_matches_on_any_of_its_texts() {
    // A Tab matches on its name or its terminal title; a Host on its name or
    // its ssh_config alias.
    let candidates = [
        Candidate::new(ItemKey::new(ItemKind::Tab, "dev/3"), "api").with_text("vim src/main.rs"),
        Candidate::new(ItemKey::new(ItemKind::Host, "prod-db-1"), "prod-db-1").with_text("db"),
    ];
    let hits = search("main", &candidates, &RecentItems::new());
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].index, hits[0].text), (0, 1));
    assert_eq!(candidates[0].texts()[hits[0].text], "vim src/main.rs");

    let hits = search("db", &candidates, &RecentItems::new());
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].index, 1);
}

#[test]
fn the_recent_list_keeps_the_latest_fifty_distinct_items() {
    assert_eq!(RECENT_CAPACITY, 50);
    let mut recent = RecentItems::new();
    for i in 0..60 {
        recent.record(ItemKey::command(&format!("x.cmd{i}")));
    }
    assert_eq!(recent.len(), 50);
    assert_eq!(recent.rank(&ItemKey::command("x.cmd59")), Some(0));
    assert_eq!(recent.rank(&ItemKey::command("x.cmd10")), Some(49));
    assert_eq!(recent.rank(&ItemKey::command("x.cmd9")), None);

    // Using an item again moves it to the front without duplicating it.
    recent.record(ItemKey::command("x.cmd10"));
    assert_eq!(recent.len(), 50);
    assert_eq!(recent.rank(&ItemKey::command("x.cmd10")), Some(0));
    assert_eq!(recent.rank(&ItemKey::command("x.cmd59")), Some(1));
}

/// The part of the Workspace state file these tests need.
#[derive(Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    recent: RecentItems,
}

#[test]
fn the_recent_list_survives_a_round_trip_through_the_state_file() {
    let mut recent = RecentItems::new();
    recent.record(ItemKey::new(ItemKind::Host, "prod"));
    recent.record(ItemKey::new(ItemKind::Session, "dev/7"));
    recent.record(ItemKey::command("theme.choose"));

    let text = toml::to_string(&StateFile {
        recent: recent.clone(),
    })
    .unwrap();
    let loaded: StateFile = toml::from_str(&text).unwrap();
    assert_eq!(loaded.recent, recent);
    let order: Vec<&ItemKey> = loaded.recent.iter().collect();
    assert_eq!(
        order,
        [
            &ItemKey::command("theme.choose"),
            &ItemKey::new(ItemKind::Session, "dev/7"),
            &ItemKey::new(ItemKind::Host, "prod"),
        ]
    );
}

#[test]
fn loading_drops_unknown_kinds_duplicates_and_entries_beyond_fifty() {
    let mut text = String::from(
        r#"
        [[recent]]
        kind = "command"
        id = "theme.choose"
        [[recent]]
        kind = "something-newer"
        id = "x"
        [[recent]]
        kind = "command"
        id = "theme.choose"
        "#,
    );
    for i in 0..60 {
        text.push_str(&format!("[[recent]]\nkind = \"tab\"\nid = \"t{i}\"\n"));
    }
    let loaded: StateFile = toml::from_str(&text).unwrap();
    assert_eq!(loaded.recent.len(), 50);
    assert_eq!(
        loaded.recent.rank(&ItemKey::command("theme.choose")),
        Some(0)
    );
    assert_eq!(
        loaded.recent.rank(&ItemKey::new(ItemKind::Tab, "t0")),
        Some(1)
    );
    assert_eq!(
        loaded.recent.rank(&ItemKey::new(ItemKind::Tab, "t48")),
        Some(49)
    );
    assert_eq!(
        loaded.recent.rank(&ItemKey::new(ItemKind::Tab, "t49")),
        None
    );

    let empty: StateFile = toml::from_str("").unwrap();
    assert_eq!(empty.recent.len(), 0);
}

#[test]
fn palette_commands_show_what_applies_with_the_current_first_key() {
    let registry = Registry::builtin();
    let mut bindings = KeyBindings::defaults(&registry);
    let table = KeysTable::new()
        .bind("palette.open", ["Ctrl+P", "Ctrl+Shift+P"])
        .bind("tab.new", Vec::<String>::new());
    assert_eq!(bindings.apply(&registry, &table), vec![]);

    let ctx = Context {
        host_connected: false,
        tab: Some(TabContext {
            read_only: true,
            move_to: Some("0.4.0".into()),
            ..TabContext::default()
        }),
    };
    let commands = registry.palette_commands(&ctx, &bindings);
    let find = |id: &str| commands.iter().find(|c| c.id.as_str() == id);

    let palette = find("palette.open").unwrap();
    assert_eq!(
        palette.key.map(|k| k.to_string()).as_deref(),
        Some("Ctrl+P")
    );
    assert_eq!(palette.disabled, None);

    let new_tab = find("tab.new").unwrap();
    assert_eq!(new_tab.key, None, "unbound");
    assert_eq!(new_tab.disabled, Some(DisabledReason::HostNotConnected));

    assert_eq!(find("session.move").unwrap().title, "Move to 0.4.0");
    assert!(find("session.take_control").is_some(), "read-only Tab");
    assert!(find("clipboard.paste").is_none(), "needs Control");
    assert!(find("recipe.run_again").is_none(), "not a Recipe Tab");

    // Their candidates search by title and remember the command ID.
    let candidates: Vec<Candidate> = commands.iter().map(|c| c.candidate()).collect();
    let hits = search("move", &candidates, &RecentItems::new());
    assert_eq!(
        candidates[hits[0].index].key(),
        &ItemKey::command("session.move")
    );
}
