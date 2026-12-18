//! Reading the config file's text with spans, so that every problem gets a
//! line number, and so that one mistake doesn't hide the others.

use std::fmt::Write as _;
use std::ops::Range;

use serde::de::DeserializeOwned;
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use super::diagnostic::{Diagnostic, Location, Severity};

/// The most problems reported for one file.
const MAX_PROBLEMS: usize = 100;

/// One step of a path through the file: a key, or an index into an array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Segment {
    Key(String),
    Index(usize),
}

/// The file's text and its parsed tree, for finding where keys are.
pub(super) struct Source<'a> {
    text: &'a str,
    root: Spanned<DeTable<'a>>,
}

/// Which part of an entry a problem points at.
#[derive(Clone, Copy, Debug)]
pub(super) enum Part {
    /// The key, for problems with the name or the whole entry.
    Key,
    /// The value.
    Value,
}

/// The problems found so far, in the order found.
pub(super) struct Problems<'s, 'a> {
    source: &'s Source<'a>,
    list: Vec<Diagnostic>,
}

impl<'a> Source<'a> {
    /// Parses `text` as TOML. A syntax error is returned as a diagnostic:
    /// only the first, because later ones mostly follow from it.
    pub(super) fn parse(text: &'a str) -> Result<Source<'a>, Diagnostic> {
        match DeTable::parse(text) {
            Ok(root) => Ok(Source { text, root }),
            Err(error) => {
                let mut message = error.message().trim_end().to_owned();
                // A Host or Recipe defined twice: say which.
                let key = error.span().and_then(|span| text.get(span));
                if let Some(key) = key.filter(|key| message == "duplicate key" && !key.is_empty()) {
                    write!(message, " `{key}`").unwrap();
                }
                Err(Diagnostic {
                    severity: Severity::Error,
                    location: error
                        .span()
                        .map(|span| Location::of_offset(text, span.start)),
                    message,
                })
            }
        }
    }

    /// Deserializes the whole file as `T`. After an error, the key it is
    /// about is left out and the rest is tried again, so that every bad
    /// value is reported. An error about a table that lost a key that way
    /// (a missing field, say) isn't the user's: it isn't reported, and the
    /// table goes too. The result leaves out every key with an error.
    pub(super) fn deserialize<T: DeserializeOwned + Default>(
        &self,
        problems: &mut Problems<'_, '_>,
    ) -> T {
        let mut root = self.root.clone();
        let mut removed: Vec<Vec<Segment>> = Vec::new();
        while problems.list.len() < MAX_PROBLEMS {
            let error = match T::deserialize(toml::de::Deserializer::from(root.clone())) {
                Ok(value) => return value,
                Err(error) => error,
            };
            let path = error
                .span()
                .and_then(|span| path_at(root.get_ref(), span.start));
            let follows_removal = path
                .as_deref()
                .is_some_and(|path| removed.iter().any(|gone| gone.starts_with(path)));
            if !follows_removal {
                let mut message = String::new();
                if let Some(path) = path.as_deref().filter(|path| !path.is_empty()) {
                    write!(message, "{}: ", display_path(path)).unwrap();
                }
                message.push_str(error.message().trim_end());
                problems.list.push(Diagnostic {
                    severity: Severity::Error,
                    location: error
                        .span()
                        .map(|span| Location::of_offset(self.text, span.start)),
                    message,
                });
            }
            match path.and_then(|path| remove_key(root.get_mut(), &path)) {
                Some(gone) => removed.push(gone),
                None => break,
            }
        }
        T::default()
    }

    /// The span of the key or value at `path`.
    pub(super) fn span(&self, path: &[Segment], part: Part) -> Option<Range<usize>> {
        let (first, rest) = path.split_first()?;
        let Segment::Key(key) = first else {
            return None;
        };
        let (mut key_span, mut value) = self
            .root
            .get_ref()
            .get_key_value(key.as_str())
            .map(|(key, value)| (key.span(), value))?;
        for segment in rest {
            (key_span, value) = match (segment, value.get_ref()) {
                (Segment::Key(key), DeValue::Table(table)) => table
                    .get_key_value(key.as_str())
                    .map(|(key, value)| (key.span(), value))?,
                (Segment::Index(index), DeValue::Array(array)) => {
                    let item = array.get(*index)?;
                    (item.span(), item)
                }
                _ => return None,
            };
        }
        Some(match part {
            Part::Key => key_span,
            Part::Value => value.span(),
        })
    }

    /// Where the key at `path` is in the file, for keeping file order.
    pub(super) fn key_offset(&self, path: &[Segment]) -> usize {
        self.span(path, Part::Key)
            .map_or(usize::MAX, |span| span.start)
    }

    /// The line and column of byte `offset`.
    pub(super) fn location(&self, offset: usize) -> Location {
        Location::of_offset(self.text, offset)
    }
}

impl<'s, 'a> Problems<'s, 'a> {
    pub(super) fn new(source: &'s Source<'a>) -> Problems<'s, 'a> {
        Problems {
            source,
            list: Vec::new(),
        }
    }

    /// Records a problem with the entry at `path`, prefixed by the path.
    pub(super) fn add(
        &mut self,
        severity: Severity,
        path: &[Segment],
        part: Part,
        message: impl AsRef<str>,
    ) {
        let location = self
            .source
            .span(path, part)
            .map(|span| Location::of_offset(self.source.text, span.start));
        self.list.push(Diagnostic {
            severity,
            location,
            message: format!("{}: {}", display_path(path), message.as_ref()),
        });
    }

    /// Records a problem with the entry at `path`, prefixed by the path,
    /// at byte `offset` of the file (`None`: no line).
    pub(super) fn add_at(
        &mut self,
        severity: Severity,
        path: &[Segment],
        offset: Option<usize>,
        message: impl AsRef<str>,
    ) {
        self.list.push(Diagnostic {
            severity,
            location: offset.map(|offset| self.source.location(offset)),
            message: format!("{}: {}", display_path(path), message.as_ref()),
        });
    }

    /// Records an error with the entry at `path`.
    pub(super) fn error(&mut self, path: &[Segment], part: Part, message: impl AsRef<str>) {
        self.add(Severity::Error, path, part, message);
    }

    /// How many errors were found so far.
    pub(super) fn error_count(&self) -> usize {
        self.list
            .iter()
            .filter(|problem| problem.is_error())
            .count()
    }

    /// Every problem, in file order (problems without a line last).
    pub(super) fn into_sorted(self) -> Vec<Diagnostic> {
        let mut list = self.list;
        list.sort_by_key(|diagnostic| (diagnostic.location.is_none(), diagnostic.location));
        list
    }
}

/// `hosts.web.port`, `hosts."my host"`, `recipes.api.tabs[0]`.
pub(super) fn display_path(path: &[Segment]) -> String {
    let mut text = String::new();
    for segment in path {
        match segment {
            Segment::Index(index) => write!(text, "[{index}]").unwrap(),
            Segment::Key(key) => {
                if !text.is_empty() {
                    text.push('.');
                }
                let bare = !key.is_empty()
                    && key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                if bare {
                    text.push_str(key);
                } else {
                    text.push_str(&toml_string(key));
                }
            }
        }
    }
    text
}

/// `key` as a TOML basic string.
fn toml_string(key: &str) -> String {
    let mut quoted = String::from('"');
    for c in key.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            c if c.is_control() => write!(quoted, "\\u{:04X}", c as u32).unwrap(),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// The path to the innermost key or value at byte `offset`. The spans of
/// tables written as `[headers]` cover only the header, so every entry is
/// searched, not just those whose parent's span contains `offset`.
fn path_at(table: &DeTable<'_>, offset: usize) -> Option<Vec<Segment>> {
    for (key, value) in table.iter() {
        let segment = Segment::Key(key.get_ref().to_string());
        if let Some(mut inner) = path_in_value(value.get_ref(), offset) {
            inner.insert(0, segment);
            return Some(inner);
        }
        if contains(&key.span(), offset) || contains(&value.span(), offset) {
            return Some(vec![segment]);
        }
    }
    None
}

fn path_in_value(value: &DeValue<'_>, offset: usize) -> Option<Vec<Segment>> {
    match value {
        DeValue::Table(table) => path_at(table, offset),
        DeValue::Array(array) => array.iter().enumerate().find_map(|(index, item)| {
            let mut inner = path_in_value(item.get_ref(), offset)
                .or_else(|| contains(&item.span(), offset).then(Vec::new))?;
            inner.insert(0, Segment::Index(index));
            Some(inner)
        }),
        _ => None,
    }
}

fn contains(span: &Range<usize>, offset: usize) -> bool {
    span.start <= offset && offset < span.end.max(span.start + 1)
}

/// Removes the innermost key on `path`. An array's items can't be
/// removed one by one, so for a bad item the key holding the array goes.
/// The path of what was removed.
fn remove_key(root: &mut DeTable<'_>, path: &[Segment]) -> Option<Vec<Segment>> {
    let last_key = path
        .iter()
        .rposition(|segment| matches!(segment, Segment::Key(_)))?;
    let path = &path[..=last_key];
    remove_in_table(root, path).then(|| path.to_vec())
}

fn remove_in_table(table: &mut DeTable<'_>, path: &[Segment]) -> bool {
    match path {
        [Segment::Key(key)] => table.remove(key.as_str()).is_some(),
        [Segment::Key(key), rest @ ..] => table
            .get_mut(key.as_str())
            .is_some_and(|value| remove_in_value(value.get_mut(), rest)),
        _ => false,
    }
}

fn remove_in_value(value: &mut DeValue<'_>, path: &[Segment]) -> bool {
    match (value, path) {
        (DeValue::Table(table), _) => remove_in_table(table, path),
        (DeValue::Array(array), [Segment::Index(index), rest @ ..]) => array
            .get_mut(*index)
            .is_some_and(|item| remove_in_value(item.get_mut(), rest)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    //! The recovery works for any table, arrays of tables (Recipes' Tabs)
    //! and arrays of values (their commands) included. A shape of its own
    //! is used here, so that this doesn't change with the config file.

    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Default, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Shape {
        recipes: BTreeMap<String, Recipe>,
    }

    #[derive(Debug, Default, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Recipe {
        tabs: Vec<Tab>,
    }

    #[derive(Debug, Default, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Tab {
        name: String,
        #[serde(default)]
        commands: Vec<String>,
    }

    #[test]
    fn every_bad_value_in_arrays_of_tables_is_reported() {
        let text = r#"[recipes.api]
[[recipes.api.tabs]]
name = "server"
commands = ["make run", 5]

[[recipes.api.tabs]]
name = 7
directory = "~/api"
"#;
        let source = Source::parse(text).unwrap();
        let mut problems = Problems::new(&source);

        let _: Shape = source.deserialize(&mut problems);

        let found: Vec<(usize, String)> = problems
            .into_sorted()
            .into_iter()
            .map(|problem| (problem.location.unwrap().line, problem.message))
            .collect();
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(found[0].0, 4);
        assert!(
            found[0]
                .1
                .starts_with("recipes.api.tabs[0].commands[1]: invalid type: integer `5`"),
            "{found:?}"
        );
        assert_eq!(found[1].0, 7);
        assert!(
            found[1]
                .1
                .starts_with("recipes.api.tabs[1].name: invalid type: integer `7`"),
            "{found:?}"
        );
        assert_eq!(found[2].0, 8);
        assert!(
            found[2]
                .1
                .starts_with("recipes.api.tabs[1].directory: unknown field"),
            "{found:?}"
        );
    }
}
