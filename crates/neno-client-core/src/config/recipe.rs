//! Recipes in the config file (ADR 0017): named sets of Tabs that neno
//! opens in one step.

use std::collections::BTreeMap;

use super::file::{RecipeEntry, TabEntry};
use super::parse::{Part, Problems, Segment, Source, display_path};
use super::{CheckContext, Severity};
use crate::local::LOCAL_HOST;

/// A Recipe from the config file's `[recipes.<name>]` table, checked: its
/// names are valid, and every Tab's Host is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    /// The Recipe's name: ASCII letters, digits, `-` and `_`, so that it can
    /// be part of its command's ID (`recipe.open.<name>`).
    pub name: String,
    /// Its Tabs, in the order they open. Never empty.
    pub tabs: Vec<RecipeTab>,
}

/// One Tab of a [`Recipe`], and the Session it creates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeTab {
    /// The Tab's name, unique in its Recipe, with the same characters as a
    /// Recipe's name. It names the Session the Tab creates, and the
    /// Session records it with the Recipe's name, so that opening the
    /// Recipe again finds the Session even after it was renamed.
    pub name: String,
    /// The Host the Tab opens on: its own `host`, else the Recipe's. The
    /// name of a Host in `[hosts]`, of an ssh_config alias, or `local`, the
    /// Local Host.
    pub host: String,
    /// The directory on the Host that the shell starts in, as written: `~`
    /// is the home directory there, and relative paths start in it.
    pub directory: Option<String>,
    /// The commands to type at the prompt, in order. None holds a line
    /// break or another control character, and none is blank.
    pub commands: Vec<String>,
    /// Whether to focus this Tab once the Recipe is open. At most one Tab
    /// of a Recipe has it.
    pub focus: bool,
}

/// The Recipes of `[recipes]`, in file order, checked. `host_names` are
/// the names in `[hosts]`; `context` knows the ssh_config aliases.
pub(super) fn recipes(
    entries: BTreeMap<String, RecipeEntry>,
    host_names: &[String],
    context: &CheckContext,
    source: &Source<'_>,
    problems: &mut Problems<'_, '_>,
) -> Vec<Recipe> {
    let mut recipes: Vec<(usize, Recipe)> = Vec::new();
    for (name, entry) in entries {
        let path = vec![Segment::Key("recipes".into()), Segment::Key(name.clone())];
        let mut checker = Checker {
            host_names,
            context,
            problems,
        };
        if let Some(problem) = name_problem(&name, "a Recipe's") {
            checker.problems.error(&path, Part::Key, problem);
        }
        let default_host = entry.host.as_deref();
        if let Some(host) = default_host {
            checker.check_host(&with(&path, "host"), host);
        }
        let tabs_path = with(&path, "tabs");
        if entry.tabs.is_empty() {
            checker
                .problems
                .error(&tabs_path, Part::Value, "a Recipe needs at least one Tab");
        }
        let mut tabs: Vec<RecipeTab> = Vec::new();
        for (index, tab) in entry.tabs.into_iter().enumerate() {
            let mut tab_path = tabs_path.clone();
            tab_path.push(Segment::Index(index));
            tabs.push(checker.tab(&tab_path, tab, default_host, &tabs));
        }
        recipes.push((source.key_offset(&path), Recipe { name, tabs }));
    }
    recipes.sort_by_key(|(offset, _)| *offset);
    recipes.into_iter().map(|(_, recipe)| recipe).collect()
}

struct Checker<'c, 'p, 's, 'a> {
    host_names: &'c [String],
    context: &'c CheckContext,
    problems: &'p mut Problems<'s, 'a>,
}

impl Checker<'_, '_, '_, '_> {
    /// Checks one Tab, given the Tabs of its Recipe before it.
    fn tab(
        &mut self,
        path: &[Segment],
        tab: TabEntry,
        default_host: Option<&str>,
        earlier: &[RecipeTab],
    ) -> RecipeTab {
        let name_path = with(path, "name");
        if let Some(problem) = name_problem(&tab.name, "a Tab's") {
            self.problems.error(&name_path, Part::Value, problem);
        } else if let Some(index) = earlier.iter().position(|other| other.name == tab.name) {
            self.problems.error(
                &name_path,
                Part::Value,
                format!(
                    "tabs[{index}] has this name already: each Tab of a Recipe needs its own name"
                ),
            );
        }
        if let Some(host) = &tab.host {
            self.check_host(&with(path, "host"), host);
        } else if default_host.is_none() {
            self.problems.error(
                path,
                Part::Key,
                format!(
                    "the Tab `{}` has no `host`, and the Recipe has no `host` for its Tabs",
                    tab.name
                ),
            );
        }
        if let Some(directory) = &tab.directory {
            let problem = if directory.is_empty() {
                Some("the path is empty")
            } else if directory.chars().any(char::is_control) {
                Some("a path can't contain line breaks, tabs or other control characters")
            } else {
                None
            };
            if let Some(problem) = problem {
                self.problems
                    .error(&with(path, "directory"), Part::Value, problem);
            }
        }
        let commands_path = with(path, "commands");
        for (index, command) in tab.commands.iter().enumerate() {
            let problem = if command.0.chars().any(char::is_control) {
                Some(
                    "a command can't contain line breaks, tabs or other control characters: \
                     put each command in its own string",
                )
            } else if command.0.trim().is_empty() {
                Some("a command can't be blank")
            } else {
                None
            };
            if let Some(problem) = problem {
                let mut command_path = commands_path.clone();
                command_path.push(Segment::Index(index));
                self.problems.error(&command_path, Part::Value, problem);
            }
        }
        if tab.focus
            && let Some(index) = earlier.iter().position(|other| other.focus)
        {
            self.problems.error(
                &with(path, "focus"),
                Part::Value,
                format!("tabs[{index}] is focused already: only one Tab of a Recipe can be"),
            );
        }
        RecipeTab {
            host: tab
                .host
                .or_else(|| default_host.map(str::to_owned))
                .unwrap_or_default(),
            name: tab.name,
            directory: tab.directory,
            commands: tab.commands.into_iter().map(|command| command.0).collect(),
            focus: tab.focus,
        }
    }

    /// Reports `host` unless it names the Local Host, a Host in `[hosts]`
    /// or an ssh_config alias.
    fn check_host(&mut self, path: &[Segment], host: &str) {
        if let Some(warning) = super::host::local_spelling_warning(host) {
            self.problems
                .add(Severity::Warning, path, Part::Value, warning);
        }
        if host == LOCAL_HOST
            || self.host_names.iter().any(|name| name == host)
            || self.context.is_ssh_alias(host)
        {
            return;
        }
        let table = display_path(&[Segment::Key("hosts".into()), Segment::Key(host.into())]);
        let mut message = format!(
            "there is no Host `{host}`: add a `[{table}]` table, or a `Host {host}` alias to ~/.ssh/config"
        );
        if let Some(problem) = &self.context.ssh_config_problem {
            message.push_str(&format!(" ({problem})"));
        }
        self.problems.error(path, Part::Value, message);
    }
}

/// `path` with `key` added.
fn with(path: &[Segment], key: &str) -> Vec<Segment> {
    let mut path = path.to_vec();
    path.push(Segment::Key(key.into()));
    path
}

/// What's wrong with a Recipe's or Tab's name (`whose`), if anything.
fn name_problem(name: &str, whose: &str) -> Option<String> {
    if name.is_empty() {
        Some(format!("{whose} name can't be empty"))
    } else if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(format!(
            "{whose} name can use only ASCII letters, digits, `-` and `_`"
        ))
    } else {
        None
    }
}
