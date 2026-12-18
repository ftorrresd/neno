//! The `[keys]` table (command-palette spec, ADR 0016): which keys run
//! which commands, checked against the command registry.

use std::borrow::Cow;
use std::collections::BTreeMap;

use neno_commands::{Command, CommandId, Context, KeyCombo, KeysProblem, KeysTable, Registry, ids};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde_json::{Map, Value, json};

use super::file::NAME_PATTERN;
use super::parse::{Part, Problems, Segment, Source};
use super::{Recipe, Severity};

/// The commands a configuration has: the built-in ones, then one per
/// Recipe.
pub(super) fn registry(recipes: &[Recipe]) -> Registry {
    let mut registry = Registry::builtin();
    for recipe in recipes {
        // A Recipe's name is checked to fit in a command ID, and no two
        // Recipes share one: neither can fail.
        if let Ok(command) = Command::open_recipe(&recipe.name) {
            let _ = registry.register(command);
        }
    }
    registry
}

/// Checks the `[keys]` table against the commands of `registry`: unknown
/// IDs, malformed keys, commands listed twice and keys bound to more than
/// one command are errors; old IDs (aliases) are warnings that name the
/// current ID, and so are the commands of Recipes the file doesn't have
/// (deleting a Recipe leaves its key doing nothing, not the file invalid).
pub(super) fn check(
    table: &KeysTable,
    registry: &Registry,
    source: &Source<'_>,
    problems: &mut Problems<'_, '_>,
) {
    let entries = Entries::find(table, source);
    for problem in table.check(registry) {
        match problem {
            KeysProblem::UnknownCommand { id } if KeysProblem::is_recipe_command(&id) => {
                let entry = entries.written(&id);
                let name = &id[ids::RECIPE_OPEN_PREFIX.len()..];
                problems.add_at(
                    Severity::Warning,
                    &entry.path,
                    entry.key_offset,
                    format!(
                        "there is no Recipe called {name}, so this key does nothing; \
                         delete it, or add [recipes.{name}]"
                    ),
                );
            }
            KeysProblem::UnknownCommand { id } => {
                let entry = entries.written(&id);
                let hint = match closest_id(&id, registry) {
                    Some(close) => format!(" (did you mean `{close}`?)"),
                    None => String::new(),
                };
                problems.add_at(
                    Severity::Error,
                    &entry.path,
                    entry.key_offset,
                    format!(
                        "no command has this ID{hint}; `neno config schema` lists every command ID"
                    ),
                );
            }
            KeysProblem::Alias { alias, id } => {
                let entry = entries.written(&alias);
                problems.add_at(
                    Severity::Warning,
                    &entry.path,
                    entry.key_offset,
                    format!("this is an old ID of `{id}`: write `{id}` instead"),
                );
            }
            KeysProblem::DuplicateCommand { id } => {
                let mut listed: Vec<&Entry> = entries.of(&id, registry).collect();
                listed.sort_by_key(|entry| entry.key_offset);
                if let [first, .., last] = listed.as_slice() {
                    let line = match first.key_offset {
                        Some(offset) => format!(", at line {}", source.location(offset).line),
                        None => String::new(),
                    };
                    problems.add_at(
                        Severity::Error,
                        &last.path,
                        last.key_offset,
                        format!("{id} is in [keys] already{line}"),
                    );
                }
            }
            KeysProblem::InvalidKey {
                command,
                key,
                error,
            } => {
                let entry = entries.written(&command);
                problems.add_at(
                    Severity::Error,
                    &entry.path,
                    entry.key_string_offset(&key, source),
                    format!("{key:?}: {error}"),
                );
            }
            KeysProblem::Conflict { key, commands } => {
                conflict(key, &commands, &entries, registry, source, problems);
            }
        }
    }
}

/// Reports a key bound to more than one command, at the last place in
/// the table that binds it.
fn conflict(
    key: KeyCombo,
    commands: &[CommandId],
    entries: &Entries,
    registry: &Registry,
    source: &Source<'_>,
    problems: &mut Problems<'_, '_>,
) {
    // Where the table gives each command the key; `None` for a default.
    let mut binders: Vec<(&CommandId, Option<(&Entry, &str)>)> = commands
        .iter()
        .map(|id| {
            let place = entries.of(id, registry).find_map(|entry| {
                entry
                    .keys
                    .iter()
                    .find(|written| written.parse::<KeyCombo>() == Ok(key))
                    .map(|written| (entry, written.as_str()))
            });
            (id, place)
        })
        .collect();
    // The table's in file order, then the defaults.
    binders.sort_by_key(|(_, place)| match place {
        Some((entry, _)) => (0, entry.key_offset),
        None => (1, None),
    });
    let mut message = format!("{key} is bound to more than one command: ");
    for (index, (id, place)) in binders.iter().enumerate() {
        match index {
            0 => {}
            _ if index + 1 == binders.len() => message.push_str(" and "),
            _ => message.push_str(", "),
        }
        message.push_str(id.as_str());
        if place.is_none() {
            message.push_str(&format!(" (its default key; `\"{id}\" = []` unbinds it)"));
        }
    }
    message.push_str("; a key can run only one command");
    let last = binders.iter().rev().find_map(|(_, place)| *place);
    match last {
        Some((entry, written)) => problems.add_at(
            Severity::Error,
            &entry.path,
            entry.key_string_offset(written, source),
            message,
        ),
        None => problems.add_at(Severity::Error, &[keys_segment()], None, message),
    }
}

fn keys_segment() -> Segment {
    Segment::Key("keys".into())
}

/// The table's entries, with where each is in the file.
struct Entries(Vec<Entry>);

/// One entry of the table.
struct Entry {
    /// The command ID as written.
    written: String,
    /// The key strings as written.
    keys: Vec<String>,
    /// Its path in the file: `keys."tab.new"`, or `keys.tab.new` for an
    /// unquoted dotted ID.
    path: Vec<Segment>,
    /// Where its ID starts.
    key_offset: Option<usize>,
}

impl Entries {
    fn find(table: &KeysTable, source: &Source<'_>) -> Entries {
        let mut found: Vec<Entry> = Vec::new();
        for entry in table.entries() {
            // The same ID can be written twice, quoted and unquoted: give
            // each entry its own place.
            let path = paths(&entry.command)
                .into_iter()
                .filter(|path| source.span(path, Part::Key).is_some())
                .find(|path| !found.iter().any(|other| other.path == *path))
                .unwrap_or_else(|| vec![keys_segment(), Segment::Key(entry.command.clone())]);
            found.push(Entry {
                key_offset: id_offset(&path, source),
                written: entry.command.clone(),
                keys: entry.keys.clone(),
                path,
            });
        }
        Entries(found)
    }

    /// The entry with this ID as written.
    fn written(&self, written: &str) -> &Entry {
        self.0
            .iter()
            .find(|entry| entry.written == written)
            .expect("problems name the table's entries")
    }

    /// The entries for the command `id`, under its ID or an alias.
    fn of<'a>(
        &'a self,
        id: &'a CommandId,
        registry: &'a Registry,
    ) -> impl Iterator<Item = &'a Entry> {
        self.0.iter().filter(move |entry| {
            registry
                .lookup(&entry.written)
                .is_some_and(|found| found.command.id() == id)
        })
    }
}

impl Entry {
    /// Where the key string `written` is: the item of a list, or the value.
    fn key_string_offset(&self, written: &str, source: &Source<'_>) -> Option<usize> {
        let item = self
            .keys
            .iter()
            .position(|key| key == written)
            .and_then(|index| {
                let mut path = self.path.clone();
                path.push(Segment::Index(index));
                source.span(&path, Part::Value)
            });
        item.or_else(|| source.span(&self.path, Part::Value))
            .map(|span| span.start)
    }
}

/// How many of an ID's dots [`paths`] tries splitting at (2⁸ paths).
const SPLIT_DOTS: usize = 8;

/// Every way the dotted `id` can be written under `[keys]`: quoted whole
/// (`"recipe.open.api"`) first, then split at some of its dots
/// (`recipe."open.api"`, …, `recipe.open.api`). Only the first
/// [`SPLIT_DOTS`] dots are tried as splits; later ones stay quoted.
fn paths(id: &str) -> Vec<Vec<Segment>> {
    let parts: Vec<&str> = id.split('.').collect();
    let splits = 1usize << (parts.len() - 1).min(SPLIT_DOTS);
    let mut paths: Vec<Vec<Segment>> = (0..splits)
        .map(|mask| {
            let mut path = vec![keys_segment()];
            let mut current = parts[0].to_owned();
            for (index, part) in parts.iter().enumerate().skip(1) {
                // The ID comes from the file: a dot past the ones tried
                // must not become a shift past the mask's width.
                let dot = index - 1;
                if dot < SPLIT_DOTS && mask & (1 << dot) != 0 {
                    path.push(Segment::Key(std::mem::take(&mut current)));
                    current.push_str(part);
                } else {
                    current.push('.');
                    current.push_str(part);
                }
            }
            path.push(Segment::Key(current));
            path
        })
        .collect();
    paths.sort_by_key(Vec::len);
    paths
}

/// Where an entry's ID starts: its first part, when the whole ID is on
/// one line (`tab.new = …`), else its last part (`new = …` under a
/// `[keys.tab]` header).
fn id_offset(path: &[Segment], source: &Source<'_>) -> Option<usize> {
    let last = source.span(path, Part::Key)?.start;
    let first = source.span(&path[..2.min(path.len())], Part::Key)?.start;
    let same_line = source.location(first).line == source.location(last).line;
    Some(if same_line { first } else { last })
}

/// The command ID or alias closest to `id`, if one is a typo away.
fn closest_id(id: &str, registry: &Registry) -> Option<CommandId> {
    registry
        .commands()
        .flat_map(|command| std::iter::once(command.id()).chain(command.aliases()))
        .map(|known| (edit_distance(id, known.as_str()), known))
        .filter(|(distance, _)| *distance <= 2)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, known)| known.clone())
}

/// The optimal string alignment distance: insertions, deletions,
/// substitutions and swaps of neighbours count one each.
pub(super) fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

/// The `[keys]` table's JSON Schema: every built-in command ID and alias
/// as a property, and `recipe.open.<name>` as a pattern. TOML reads an
/// unquoted dotted ID (`palette.open = …`) as nested tables, so each ID is
/// there in that form too.
pub(super) fn schema(generator: &mut SchemaGenerator) -> Schema {
    let keys = generator.subschema_for::<Keys>();
    let entry = |description: String, deprecated: bool| {
        let mut entry = keys.clone();
        entry.insert("description".into(), description.into());
        if deprecated {
            entry.insert("deprecated".into(), true.into());
        }
        entry
    };
    let mut flat = Map::new();
    let mut nested = Tree::default();
    let context = Context::default();
    for command in Registry::builtin().commands() {
        let id = command.id().as_str();
        let default = match command.default_keys().first() {
            Some(key) => format!("Default key: {key}."),
            None => "No default key.".to_owned(),
        };
        let description = format!(
            "“{}” in the command palette. {default}",
            command.title_in(&context)
        );
        flat.insert(id.into(), entry(description.clone(), false).into());
        nested.insert(id, entry(description, false).into());
        for alias in command.aliases() {
            let description = format!("The old ID of `{id}`: write `{id}` instead.");
            flat.insert(alias.to_string(), entry(description.clone(), true).into());
            nested.insert(alias.as_str(), entry(description, true).into());
        }
    }
    let recipe_description = "Opens the Recipe `<name>` (`[recipes.<name>]`). No default key.";
    let recipe_ids = ids::RECIPE_OPEN_PREFIX.trim_end_matches('.');
    nested.insert(
        recipe_ids,
        json!({
            "type": "object",
            "propertyNames": { "pattern": NAME_PATTERN },
            "additionalProperties": entry(recipe_description.to_owned(), false),
        }),
    );
    let recipe_pattern = format!(
        "^{}{}",
        regex_escape(ids::RECIPE_OPEN_PREFIX),
        NAME_PATTERN.trim_start_matches('^')
    );
    let mut properties = flat;
    properties.extend(nested.into_schemas());
    json_schema!({
        "type": "object",
        "properties": properties,
        "patternProperties": {
            recipe_pattern: entry(recipe_description.to_owned(), false),
        },
        "additionalProperties": false,
    })
}

/// Command IDs split at their dots, as TOML nests unquoted dotted keys.
#[derive(Default)]
struct Tree(BTreeMap<String, Node>);

enum Node {
    Leaf(Value),
    Branch(Tree),
}

impl Tree {
    /// Adds `schema` at the dotted `id`. An ID that is a prefix of another
    /// can't be both a value and a table in TOML: the first one stays.
    fn insert(&mut self, id: &str, schema: Value) {
        let (first, rest) = match id.split_once('.') {
            Some((first, rest)) => (first, Some(rest)),
            None => (id, None),
        };
        match rest {
            None => {
                self.0.entry(first.to_owned()).or_insert(Node::Leaf(schema));
            }
            Some(rest) => {
                let node = self
                    .0
                    .entry(first.to_owned())
                    .or_insert_with(|| Node::Branch(Tree::default()));
                if let Node::Branch(tree) = node {
                    tree.insert(rest, schema);
                }
            }
        }
    }

    /// The schemas of the top-level names: a table of the names below.
    fn into_schemas(self) -> Map<String, Value> {
        self.0
            .into_iter()
            .map(|(name, node)| {
                let schema = match node {
                    Node::Leaf(schema) => schema,
                    Node::Branch(tree) => json!({
                        "description": format!(
                            "The `{name}.…` IDs written unquoted (`{name}.x = …`), which TOML reads as a table."
                        ),
                        "type": "object",
                        "properties": tree.into_schemas(),
                        "additionalProperties": false,
                    }),
                };
                (name, schema)
            })
            .collect()
    }
}

fn regex_escape(text: &str) -> String {
    text.replace('.', "\\.")
}

/// One key or a list of keys, as a `[keys]` entry has them.
pub(super) struct Keys;

impl JsonSchema for Keys {
    fn schema_name() -> Cow<'static, str> {
        "Keys".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let key = generator.subschema_for::<Key>();
        json_schema!({
            "description": "One key, or a list of keys whose first one the command palette shows. An empty list unbinds the command.",
            "anyOf": [
                key,
                { "type": "array", "items": key },
            ],
        })
    }
}

/// A key string.
struct Key;

impl JsonSchema for Key {
    fn schema_name() -> Cow<'static, str> {
        "Key".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "One key combination: modifiers (Ctrl, Alt, Shift, Super) and one key, joined by `+`, such as `Ctrl+Shift+P`, `Ctrl+PageDown` or `Alt+F1`. The key is a character, meaning the key that types it on the current keyboard layout without modifiers (bind `Ctrl+Shift+1`, not `Ctrl+!`), or a name: Up, Down, Left, Right, PageUp, PageDown, Home, End, Insert, Delete, Backspace, Tab, Enter, Escape, Space, Plus, F1 to F24. Names are case-insensitive. One combination only: no sequences such as `Ctrl+K Ctrl+S`.",
            "type": "string",
            "pattern": "\\S",
        })
    }
}

#[cfg(test)]
mod tests {
    //! No built-in command has been renamed yet, so the old IDs are tried
    //! on a registry of their own.

    use neno_commands::{KeysTable, Registry};

    use super::*;

    fn renamed() -> Registry {
        let id = |id: &str| CommandId::new(id).unwrap();
        let mut registry = Registry::new();
        registry
            .register(Command::new(id("tab.create"), "New tab").with_alias(id("tab.new")))
            .unwrap();
        registry
    }

    fn problems(text: &str, registry: &Registry) -> Vec<super::super::Diagnostic> {
        #[derive(serde::Deserialize, Default)]
        struct File {
            #[serde(default)]
            keys: KeysTable,
        }
        let source = Source::parse(text).unwrap();
        let mut problems = Problems::new(&source);
        let file: File = source.deserialize(&mut problems);
        check(&file.keys, registry, &source, &mut problems);
        problems.into_sorted()
    }

    #[test]
    fn an_old_id_works_with_a_warning_naming_the_new_one() {
        let text = "[keys]\n\"tab.new\" = \"Alt+T\"\n";

        let found = problems(text, &renamed());

        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].severity, Severity::Warning);
        assert_eq!(
            found[0].location.map(|at| (at.line, at.column)),
            Some((2, 1))
        );
        assert_eq!(
            found[0].message,
            "keys.\"tab.new\": this is an old ID of `tab.create`: write `tab.create` instead"
        );
    }

    #[test]
    fn an_old_id_and_the_new_one_together_list_the_command_twice() {
        let text = "[keys]\n\"tab.new\" = \"Alt+T\"\n\"tab.create\" = \"Alt+N\"\n";

        let found = problems(text, &renamed());

        let errors: Vec<_> = found.iter().filter(|problem| problem.is_error()).collect();
        assert_eq!(errors.len(), 1, "{found:?}");
        assert_eq!(errors[0].location.map(|at| at.line), Some(3));
        assert_eq!(
            errors[0].message,
            "keys.\"tab.create\": tab.create is in [keys] already, at line 2"
        );
    }

    #[test]
    fn an_id_with_more_dots_than_bits_in_a_mask_is_checked_without_panicking() {
        // Found by the `config` fuzz target: 66 dots shifted by 64.
        let id = format!("a{}", ".b".repeat(70));

        let found = paths(&id);

        assert_eq!(found.len(), 1 << SPLIT_DOTS);
        assert_eq!(found[0], vec![keys_segment(), Segment::Key(id.clone())]);
        let text = format!("[keys]\n\"{id}\" = \"Alt+T\"\n");
        assert!(!problems(&text, &Registry::builtin()).is_empty());
    }

    #[test]
    fn a_typo_in_an_id_suggests_the_closest_one() {
        let registry = Registry::builtin();

        assert_eq!(
            closest_id("tab.nwe", &registry).map(|id| id.to_string()),
            Some("tab.new".to_owned())
        );
        assert_eq!(
            closest_id("palete.open", &registry).map(|id| id.to_string()),
            Some("palette.open".to_owned())
        );
        assert_eq!(closest_id("session.zap", &registry), None);
    }
}
