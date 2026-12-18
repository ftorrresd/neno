//! The config file's JSON Schema, for `neno config schema`.

use schemars::generate::SchemaSettings;
use serde_json::Value;

use super::file::ConfigFile;

/// The config file's JSON Schema (draft 2020-12), describing it as the
/// JSON that its TOML maps to. Derived from the types the parser reads the
/// file with, so the two agree.
pub fn schema() -> Value {
    let schema = SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ConfigFile>();
    let mut value = schema.to_value();
    tidy(&mut value);
    add_theme_file(&mut value);
    value
}

/// Adds neno's TOML Theme format (`neno_theme::toml_theme_schema`) as
/// `$defs.ThemeFile`, for the files of the themes folder. Its own `$defs`
/// move up to the root's as `ThemeFile<Name>`, so that its `$ref`s still
/// resolve.
fn add_theme_file(root: &mut Value) {
    let mut theme: Value =
        serde_json::from_str(neno_theme::toml_theme_schema()).expect("the Theme schema is JSON");
    let theme_object = theme.as_object_mut().expect("an object");
    theme_object.remove("$schema");
    let theme_defs = theme_object.remove("$defs");
    let renamed = |name: &str| {
        let mut chars = name.chars();
        let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
        format!("ThemeFile{}{}", first.unwrap_or_default(), chars.as_str())
    };
    rewrite_refs(&mut theme, &renamed);
    let defs = root
        .as_object_mut()
        .expect("an object")
        .entry("$defs")
        .or_insert_with(|| Value::Object(Default::default()))
        .as_object_mut()
        .expect("an object");
    if let Some(Value::Object(theme_defs)) = theme_defs {
        for (name, mut def) in theme_defs {
            rewrite_refs(&mut def, &renamed);
            defs.insert(renamed(&name), def);
        }
    }
    defs.insert("ThemeFile".into(), theme);
}

/// Points `#/$defs/<name>` references at `#/$defs/<renamed(name)>`.
fn rewrite_refs(value: &mut Value, renamed: &dyn Fn(&str) -> String) {
    match value {
        Value::Object(object) => {
            if let Some(Value::String(reference)) = object.get_mut("$ref")
                && let Some(name) = reference.strip_prefix("#/$defs/")
            {
                *reference = format!("#/$defs/{}", renamed(name));
            }
            object.values_mut().for_each(|v| rewrite_refs(v, renamed));
        }
        Value::Array(items) => items.iter_mut().for_each(|v| rewrite_refs(v, renamed)),
        _ => {}
    }
}

/// TOML has no null: optional keys are left out instead. Removes the
/// `null` that schemars allows for every `Option`, and `"default": null`.
/// Descriptions come from doc comments: their line breaks become spaces.
fn tidy(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if let Some(Value::String(description)) = object.get_mut("description") {
                *description = unwrap_lines(description);
            }
            if object.get("default") == Some(&Value::Null) {
                object.remove("default");
            }
            if let Some(Value::Array(types)) = object.get_mut("type") {
                types.retain(|kind| kind != "null");
                if let [single] = types.as_slice() {
                    let single = single.clone();
                    object.insert("type".into(), single);
                }
            }
            if let Some(Value::Array(alternatives)) = object.get_mut("anyOf") {
                alternatives.retain(|alternative| alternative.get("type") != Some(&"null".into()));
                if alternatives.len() == 1 {
                    let only = alternatives.remove(0);
                    object.remove("anyOf");
                    if let Value::Object(only) = only {
                        object.extend(only);
                    }
                }
            }
            object.values_mut().for_each(tidy);
        }
        Value::Array(items) => items.iter_mut().for_each(tidy),
        _ => {}
    }
}

/// Joins wrapped lines; blank lines stay paragraph breaks.
fn unwrap_lines(text: &str) -> String {
    text.split("\n\n")
        .map(|paragraph| {
            paragraph
                .split('\n')
                .map(str::trim)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
