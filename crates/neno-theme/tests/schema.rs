//! The JSON Schema of neno's TOML Theme format, for `neno config schema`.

use std::collections::BTreeSet;

use neno_theme::{ChromeRole, read_toml_theme, toml_theme_schema};
use serde_json::Value;

fn schema() -> Value {
    serde_json::from_str(toml_theme_schema()).expect("the schema is JSON")
}

fn keys(object: &Value) -> BTreeSet<String> {
    object.as_object().unwrap().keys().cloned().collect()
}

#[test]
fn the_schema_describes_every_key_a_toml_theme_may_hold() {
    let schema = schema();
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(
        schema["required"],
        serde_json::json!(["background", "foreground"])
    );

    let expected: BTreeSet<String> = [
        "background",
        "foreground",
        "cursor",
        "cursor-text",
        "selection-background",
        "selection-foreground",
        "appearance",
        "palette",
        "chrome",
    ]
    .map(String::from)
    .into();
    assert_eq!(keys(&schema["properties"]), expected);

    let chrome = &schema["properties"]["chrome"];
    assert_eq!(chrome["additionalProperties"], false);
    let roles: BTreeSet<String> = ChromeRole::ALL.map(|r| r.key().to_owned()).into();
    assert_eq!(keys(&chrome["properties"]), roles);

    assert_eq!(
        schema["properties"]["appearance"]["enum"],
        serde_json::json!(["light", "dark"])
    );
    for property in schema["properties"].as_object().unwrap().values() {
        assert!(property["description"].is_string(), "{property}");
    }
}

#[test]
fn a_theme_using_every_key_in_the_schema_reads_cleanly() {
    let schema = schema();
    let mut toml = String::new();
    for key in keys(&schema["properties"]) {
        match key.as_str() {
            "appearance" => toml.push_str("appearance = \"dark\"\n"),
            "palette" | "chrome" => {}
            colour => toml.push_str(&format!("{colour} = \"#202020\"\n")),
        }
    }
    toml.push_str("[palette]\n0 = \"#000000\"\n255 = \"#ffffff\"\n[chrome]\n");
    for key in keys(&schema["properties"]["chrome"]["properties"]) {
        let colour = if key.ends_with("-text") {
            "#ffffff"
        } else {
            "#000000"
        };
        toml.push_str(&format!("{key} = \"{colour}\"\n"));
    }
    let loaded = read_toml_theme("Everything", &toml).unwrap();
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}
