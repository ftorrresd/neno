//! The Theme settings in the config file: the top-level `theme`, naming
//! the default Theme (ADR 0015), each Host's own `theme`, and
//! `bold-is-bright`.

use schemars::{Schema, SchemaGenerator, json_schema};

use super::keys::edit_distance;
use super::parse::{Part, Problems, Segment};

/// The `theme` setting, checked: a Theme that doesn't exist is an error
/// (the last good Theme stays in effect), and is left out.
///
/// Only the bundled Themes exist so far; the themes folder next to the
/// config file (themes ticket 04) will add its Themes through
/// `CheckContext`.
pub(super) fn theme(name: Option<String>, problems: &mut Problems<'_, '_>) -> Option<String> {
    let path = [Segment::Key("theme".into())];
    checked(name?, &path, neno_theme::DEFAULT_THEME, problems)
}

/// A Host's own `theme` (`[hosts.<host>]`), checked like the top-level
/// one.
pub(super) fn host_theme(
    host: &str,
    name: Option<String>,
    problems: &mut Problems<'_, '_>,
) -> Option<String> {
    let path = [
        Segment::Key("hosts".into()),
        Segment::Key(host.into()),
        Segment::Key("theme".into()),
    ];
    checked(name?, &path, "the default Theme", problems)
}

/// `name` if it names a Theme; else an error at `path`. Leaving the
/// setting out gives `fallback`.
fn checked(
    name: String,
    path: &[Segment],
    fallback: &str,
    problems: &mut Problems<'_, '_>,
) -> Option<String> {
    if name.is_empty() {
        problems.error(
            path,
            Part::Value,
            format!("the Theme name is empty: leave `theme` out for {fallback}"),
        );
        return None;
    }
    if neno_theme::bundled_theme(&name).is_none() {
        let hint = match suggestions(&name).as_slice() {
            [] => String::new(),
            names => format!(
                " (did you mean {}?)",
                names
                    .iter()
                    .map(|name| format!("{name:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        problems.error(
            path,
            Part::Value,
            format!(
                "there is no Theme named {name:?}{hint}; `neno config schema` lists the \
                 bundled Themes"
            ),
        );
        return None;
    }
    Some(name)
}

/// The names `name` may have meant: the one closest to it if it is a typo
/// away, else every Theme of a family it names (`"Gruvbox"`).
fn suggestions(name: &str) -> Vec<&'static str> {
    let wanted = name.to_lowercase();
    let names = || {
        neno_theme::bundled_themes()
            .iter()
            .map(|bundled| bundled.theme().name())
    };
    let closest = names()
        .map(|known| (edit_distance(&wanted, &known.to_lowercase()), known))
        .filter(|(distance, _)| *distance <= 2)
        .min_by_key(|(distance, _)| *distance);
    if let Some((_, known)) = closest {
        return vec![known];
    }
    let family = format!("{wanted} ");
    names()
        .filter(|known| known.to_lowercase().starts_with(&family))
        .collect()
}

/// The `theme` setting's JSON Schema: a name, with the bundled Themes as
/// examples (a Theme of the themes folder can have any name).
pub(super) fn schema(_: &mut SchemaGenerator) -> Schema {
    let names: Vec<&str> = neno_theme::bundled_themes()
        .iter()
        .map(|bundled| bundled.theme().name())
        .collect();
    json_schema!({
        "type": "string",
        "minLength": 1,
        "examples": names,
    })
}
