//! The config file's JSON Schema (`neno config schema`) describes exactly
//! what the parser accepts.

use neno_client_core::config::{self, Config};
use serde_json::{Value, json};

/// Whether `toml` is valid according to the schema.
fn schema_accepts(toml: &str) -> bool {
    let schema = config::schema();
    let validator = jsonschema::draft202012::new(&schema).expect("a valid JSON Schema");
    let instance: Value = toml::from_str(toml).expect("TOML");
    validator.is_valid(&instance)
}

#[test]
fn the_schema_is_draft_2020_12_and_describes_hosts() {
    let schema = config::schema();

    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["additionalProperties"], false);
    assert!(
        schema["description"]
            .as_str()
            .unwrap()
            .contains("neno config check")
    );
    let hosts = &schema["properties"]["hosts"];
    assert!(
        hosts["description"]
            .as_str()
            .unwrap()
            .contains("~/.ssh/config")
    );
    let host = &schema["$defs"]["Host"];
    assert_eq!(host["additionalProperties"], false);
    let properties: Vec<&str> = host["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(properties, ["address", "identity-file", "port", "user"]);
    assert_eq!(
        host["properties"]["port"],
        json!({
            "description": host["properties"]["port"]["description"],
            "type": "integer",
            "minimum": 1,
            "maximum": 65535,
        })
    );
    for property in properties {
        assert!(
            host["properties"][property]["description"].is_string(),
            "{property}"
        );
    }
    // TOML has no null.
    assert!(!schema.to_string().contains("null"), "{schema:#}");
    // Descriptions come from wrapped doc comments, but read as one line.
    assert!(!schema.to_string().contains("\\n"), "{schema:#}");
}

#[test]
fn the_schema_and_the_parser_agree() {
    let samples = [
        "",
        "[hosts.dev]\n",
        "[hosts.web]\naddress = \"web.example.com\"\nuser = \"deploy\"\nport = 2222\nidentity-file = \"~/.ssh/web\"\n",
        "hosts = { a = { port = 22 } }\n",
        "[hosts.web]\nhostname = \"web\"\n",
        "[hosts.web]\nport = 0\n",
        "[hosts.web]\nport = 65536\n",
        "[hosts.web]\nport = \"22\"\n",
        "[hosts.web]\nuser = 7\n",
        "hosts = 5\n",
        "[hosts.\"\"]\naddress = \"x\"\n",
        "[hosts.\" x\"]\naddress = \"x\"\n",
        "[hosts.web]\naddress = \"web example\"\n",
        "[hosts.web]\naddress = \"-oProxyCommand=x\"\n",
        "[hosts.web]\naddress = \"\"\n",
        "[hosts.web]\nuser = \"\"\n",
        "[hosts.web]\nidentity-file = \"\"\n",
        "theme = \"Dracula\"\n",
    ];
    for sample in samples {
        assert_eq!(
            schema_accepts(sample),
            Config::parse(sample).is_ok(),
            "schema and parser disagree on {sample:?}"
        );
    }
}
