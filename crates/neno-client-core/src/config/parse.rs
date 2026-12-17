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
            Err(error) => Err(Diagnostic {
                severity: Severity::Error,
                location: error
                    .span()
                    .map(|span| Location::of_offset(text, span.start)),
                message: error.message().trim_end().to_owned(),
            }),
        }
    }

    /// Deserializes the whole file as `T`. After an error, the key it is
    /// about is left out and the rest is tried again, so that every bad
    /// value is reported. The result leaves out every key with an error.
    pub(super) fn deserialize<T: DeserializeOwned + Default>(
        &self,
        problems: &mut Problems<'_, '_>,
    ) -> T {
        let mut root = self.root.clone();
        while problems.list.len() < MAX_PROBLEMS {
            let error = match T::deserialize(toml::de::Deserializer::from(root.clone())) {
                Ok(value) => return value,
                Err(error) => error,
            };
            let path = error
                .span()
                .and_then(|span| path_at(root.get_ref(), span.start));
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
            if !path.is_some_and(|path| remove_key(root.get_mut(), &path)) {
                break;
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

/// Removes the innermost key on `path` (an array's items can't be removed
/// one by one, so a key holding the array goes instead). Whether anything
/// was removed.
fn remove_key(root: &mut DeTable<'_>, path: &[Segment]) -> bool {
    let Some(last_key) = path
        .iter()
        .rposition(|segment| matches!(segment, Segment::Key(_)))
    else {
        return false;
    };
    let Segment::Key(key) = &path[last_key] else {
        return false;
    };
    let mut table = root;
    for segment in &path[..last_key] {
        let Segment::Key(parent) = segment else {
            return false;
        };
        match table.get_mut(parent.as_str()).map(Spanned::get_mut) {
            Some(DeValue::Table(inner)) => table = inner,
            _ => return false,
        }
    }
    table.remove(key.as_str()).is_some()
}
