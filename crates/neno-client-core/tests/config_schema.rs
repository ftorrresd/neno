//! The config file's JSON Schema (`neno config schema`) describes exactly
//! what the parser accepts.

use neno_client_core::config::{self, CheckContext, Config};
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
    assert_eq!(
        properties,
        [
            "address",
            "clipboard-write",
            "identity-file",
            "port",
            "user"
        ]
    );
    assert_eq!(
        host["properties"]["clipboard-write"],
        json!({
            "description": host["properties"]["clipboard-write"]["description"],
            "type": "boolean",
            "default": true,
        })
    );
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
fn the_schema_describes_recipes_and_their_tabs() {
    let schema = config::schema();

    let recipes = &schema["properties"]["recipes"];
    let description = recipes["description"].as_str().unwrap();
    assert!(
        description.contains("[[recipes.<name>.tabs]]"),
        "{description}"
    );
    assert_eq!(recipes["propertyNames"]["pattern"], "^[A-Za-z0-9_-]+$");
    let recipe = &schema["$defs"]["Recipe"];
    assert_eq!(recipe["additionalProperties"], false);
    assert_eq!(recipe["required"], json!(["tabs"]));
    assert_eq!(recipe["properties"]["tabs"]["minItems"], 1);
    let tab = &schema["$defs"]["RecipeTab"];
    assert_eq!(tab["additionalProperties"], false);
    assert_eq!(tab["required"], json!(["name"]));
    let properties: Vec<&str> = tab["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        properties,
        ["commands", "directory", "focus", "host", "name"]
    );
    for property in properties {
        assert!(
            tab["properties"][property]["description"].is_string(),
            "{property}"
        );
    }
    assert_eq!(tab["properties"]["focus"]["default"], false);
    assert_eq!(tab["properties"]["commands"]["default"], json!([]));
}

#[test]
fn the_schema_describes_the_font() {
    let schema = config::schema();

    let font = &schema["$defs"]["Font"];
    assert_eq!(schema["properties"]["font"]["$ref"], "#/$defs/Font");
    assert!(
        schema["properties"]["font"]["description"]
            .as_str()
            .unwrap()
            .contains("JetBrainsMono Nerd Font Mono")
    );
    assert_eq!(font["additionalProperties"], false);
    assert_eq!(
        font["properties"]["size"],
        json!({
            "description": font["properties"]["size"]["description"],
            "type": "number",
            "minimum": 4.0,
            "maximum": 144.0,
        })
    );
    let family = font["properties"]["family"]["description"]
        .as_str()
        .unwrap();
    assert!(family.contains("neno config fonts"), "{family}");
    assert!(family.contains("fontconfig library"), "{family}");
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
        "[hosts.web]\nclipboard-write = false\n",
        "[hosts.web]\nclipboard-write = true\n",
        "[hosts.web]\nclipboard-write = \"no\"\n",
        // Recipes, on a Host the file defines (the schema can't know which
        // Hosts exist, so unknown Hosts are left to the parser's tests).
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"server\"\ndirectory = \"~/api\"\ncommands = [\"make run\"]\nfocus = true\n",
        "[hosts.dev]\n[[recipes.api.tabs]]\nname = \"server\"\nhost = \"dev\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\ntabs = []\n",
        "[hosts.dev]\n[recipes.\"my api\"]\nhost = \"dev\"\n[[recipes.\"my api\".tabs]]\nname = \"a\"\n",
        "[hosts.dev]\n[recipes.\"\"]\nhost = \"dev\"\n[[recipes.\"\".tabs]]\nname = \"a\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a b\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\ndirectory = \"~\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\nenv = { A = \"1\" }\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\ndirectory = \"\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\ndirectory = \"a\\nb\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\ncommands = [\"make\\nrun\"]\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\ncommands = [\" \"]\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\ncommands = \"make run\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\nfocus = \"yes\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\nhost = \"\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"\"\n[[recipes.api.tabs]]\nname = \"a\"\nhost = \"dev\"\n",
        "recipes = 5\n",
        // The terminal font.
        "[font]\n",
        "[font]\nfamily = \"DejaVu Sans Mono\"\nsize = 10.5\n",
        "[font]\nsize = 4\n",
        "[font]\nsize = 144\n",
        "[font]\nsize = 3.9\n",
        "[font]\nsize = 145\n",
        "[font]\nsize = 0\n",
        "[font]\nsize = \"12\"\n",
        "[font]\nfamily = \"\"\n",
        "[font]\nfamily = \" Fira Code\"\n",
        "[font]\nfamily = \"Fira\\u0007Code\"\n",
        "[font]\nfamily = 12\n",
        "[font]\nweight = \"bold\"\n",
        "font = \"DejaVu Sans Mono\"\n",
    ];
    for sample in samples {
        assert_eq!(
            schema_accepts(sample),
            Config::parse(sample, &CheckContext::default()).is_ok(),
            "schema and parser disagree on {sample:?}"
        );
    }
}
