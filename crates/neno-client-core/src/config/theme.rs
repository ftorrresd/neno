//! The Theme settings in the config file: the top-level `theme`, naming
//! the default Theme (ADR 0015), each Host's own `theme`, and
//! `bold-is-bright`.

use schemars::{Schema, SchemaGenerator, json_schema};

use super::keys::edit_distance;
use super::parse::{Part, Problems, Segment};
use super::{CheckContext, Severity};

/// The `theme` setting, checked: a Theme that doesn't exist is an error
/// (the last good Theme stays in effect), and is left out.
///
/// The Themes are the bundled ones and those of the themes folder, which
/// `context` lists.
pub(super) fn theme(
    name: Option<String>,
    context: &CheckContext,
    problems: &mut Problems<'_, '_>,
) -> Option<String> {
    let path = [Segment::Key("theme".into())];
    checked(name?, &path, neno_theme::DEFAULT_THEME, context, problems)
}

/// A Host's own `theme` (`[hosts.<host>]`), checked like the top-level
/// one.
pub(super) fn host_theme(
    host: &str,
    name: Option<String>,
    context: &CheckContext,
    problems: &mut Problems<'_, '_>,
) -> Option<String> {
    let path = [
        Segment::Key("hosts".into()),
        Segment::Key(host.into()),
        Segment::Key("theme".into()),
    ];
    checked(name?, &path, "the default Theme", context, problems)
}

/// `name` if it names a Theme; else an error at `path`. Leaving the
/// setting out gives `fallback`.
fn checked(
    name: String,
    path: &[Segment],
    fallback: &str,
    context: &CheckContext,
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
    if !context.has_theme(&name) {
        let hint = match suggestions(&name, context).as_slice() {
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
        let yours = if context.user_themes.is_empty() {
            ""
        } else {
            ", and the themes folder holds yours"
        };
        // A warning: a Theme file deleted or renamed leaves the rest of
        // the file applying, drawn in the fallback.
        problems.add(
            Severity::Warning,
            path,
            Part::Value,
            format!(
                "there is no Theme named {name:?}{hint}, so {fallback} draws instead; \
                 `neno config schema` lists the bundled Themes{yours}"
            ),
        );
        return None;
    }
    Some(name)
}

/// The names `name` may have meant: the one closest to it if it is a typo
/// away, else every Theme of a family it names (`"Gruvbox"`).
fn suggestions<'c>(name: &str, context: &'c CheckContext) -> Vec<&'c str> {
    let wanted = name.to_lowercase();
    let names = || {
        context.user_themes.iter().map(String::as_str).chain(
            neno_theme::bundled_themes()
                .iter()
                .map(|bundled| bundled.theme().name()),
        )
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
