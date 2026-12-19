//! The config file's JSON Schema (`neno config schema`) describes exactly
//! what the parser accepts.

use neno_client_core::config::{self, CheckContext, Config};
use neno_commands::Registry;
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
            "theme",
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
fn the_schema_lists_every_command_id_and_alias() {
    let schema = config::schema();
    let keys = &schema["properties"]["keys"];

    assert_eq!(keys["additionalProperties"], false);
    assert!(
        keys["description"]
            .as_str()
            .unwrap()
            .contains("\"tab.new\" = []"),
        "{keys:#}"
    );
    let registry = Registry::builtin();
    assert!(registry.commands().len() >= 19);
    for command in registry.commands() {
        let id = command.id().as_str();
        let entry = &keys["properties"][id];
        let description = entry["description"].as_str().unwrap_or_default();
        assert!(
            description.contains(command.title()) || command.title().contains('{'),
            "{id}: {entry:#}"
        );
        if let Some(key) = command.default_keys().first() {
            assert!(
                description.contains(&key.to_string()),
                "{id}: {description}"
            );
        }
        // The unquoted dotted form: `tab.new = …` is `{ tab = { new = … } }`.
        let (prefix, last) = id.split_once('.').unwrap();
        assert!(
            keys["properties"][prefix]["properties"][last].is_object(),
            "{id}"
        );
        for alias in command.aliases() {
            assert_eq!(
                keys["properties"][alias.as_str()]["deprecated"],
                true,
                "{alias}"
            );
        }
    }
    let recipes: Vec<&String> = keys["patternProperties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(recipes, ["^recipe\\.open\\.[A-Za-z0-9_-]+$"]);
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
fn the_schema_describes_the_theme_settings() {
    let schema = config::schema();
    let theme = &schema["properties"]["theme"];

    assert_eq!(theme["type"], "string");
    assert_eq!(theme["default"], "Tokyo Night");
    let examples: Vec<&str> = theme["examples"]
        .as_array()
        .expect("the bundled Themes as examples")
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    assert_eq!(examples.len(), neno_theme::bundled_themes().len());
    for name in [
        "Tokyo Night",
        "Dracula",
        "Catppuccin Latte",
        "Rosé Pine",
        "Nord",
    ] {
        assert!(examples.contains(&name), "{name}: {examples:?}");
    }
    let description = theme["description"].as_str().unwrap();
    assert!(description.contains("Tokyo Night"), "{description}");
    assert!(description.contains("scrollback"), "{description}");

    let bold = &schema["properties"]["bold-is-bright"];
    assert_eq!(bold["type"], "boolean");
    assert_eq!(bold["default"], false);
    let description = bold["description"].as_str().unwrap();
    assert!(description.contains("8–15"), "{description}");

    let host_theme = &schema["$defs"]["Host"]["properties"]["theme"];
    assert_eq!(host_theme["type"], "string");
    assert_eq!(host_theme["examples"], theme["examples"]);
    let description = host_theme["description"].as_str().unwrap();
    assert!(description.contains("production"), "{description}");
    assert!(description.contains("~/.ssh/config"), "{description}");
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
        // The Theme settings (a Theme that doesn't exist is the parser's
        // to find: a themes folder can add any name).
        "theme = \"Dracula\"\n",
        "theme = \"catppuccin latte\"\n",
        "theme = \"\"\n",
        "theme = 7\n",
        "theme = [\"Dracula\"]\n",
        "bold-is-bright = true\n",
        "bold-is-bright = false\n",
        "bold-is-bright = 1\n",
        "bold-is-bright = \"yes\"\n",
        "theme = \"Nord\"\nbold-is-bright = true\n[hosts.dev]\n",
        "[hosts.web]\nclipboard-write = false\n",
        "[hosts.web]\nclipboard-write = true\n",
        "[hosts.web]\nclipboard-write = \"no\"\n",
        // A Host's own Theme.
        "[hosts.prod]\ntheme = \"Dracula\"\n",
        "[hosts.prod]\naddress = \"10.0.0.9\"\ntheme = \"catppuccin latte\"\n",
        "[hosts.prod]\ntheme = \"\"\n",
        "[hosts.prod]\ntheme = 7\n",
        // The Local Host: no SSH settings.
        "[hosts.local]\n",
        "[hosts.local]\ntheme = \"Dracula\"\nclipboard-write = false\n",
        "[hosts.local]\naddress = \"localhost\"\n",
        "[hosts.local]\nuser = \"me\"\n",
        "[hosts.local]\nport = 22\n",
        "[hosts.local]\nidentity-file = \"~/.ssh/id\"\n",
        "[hosts.local]\nport = 0\n",
        "[hosts.local]\nhostname = \"x\"\n",
        "[recipes.notes]\nhost = \"local\"\n[[recipes.notes.tabs]]\nname = \"a\"\n",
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
        // Key bindings, by quoted ID or unquoted dotted ID. Whether a key
        // string is a key, and keys bound twice, are left to the parser.
        "[keys]\n\"palette.open\" = \"Ctrl+P\"\n",
        "[keys]\npalette.open = \"Ctrl+P\"\n",
        "[keys]\n\"tab.next\" = [\"Ctrl+Tab\", \"Alt+Right\"]\n",
        "[keys]\n\"tab.new\" = []\n",
        "[keys.tab]\nnew = \"Alt+N\"\nclose = []\n",
        "[keys]\nsession.take_control = \"Alt+C\"\n",
        "[keys]\n\"tab.nwe\" = \"Ctrl+T\"\n",
        "[keys]\ntab.nwe = \"Ctrl+T\"\n",
        "[keys]\ntab = \"Ctrl+T\"\n",
        "[keys]\n\"tab.new\" = 5\n",
        "[keys]\n\"tab.new\" = [5]\n",
        "[keys]\n\"tab.new\" = \"\"\n",
        "[keys]\n\"tab.new\" = [\" \"]\n",
        "keys = 5\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\n[keys]\n\"recipe.open.api\" = \"Ctrl+Shift+1\"\n",
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\n[keys]\nrecipe.open.api = \"Ctrl+Shift+1\"\nrecipe.choose = \"Alt+R\"\n",
        "[keys]\n\"recipe.open.a b\" = \"Ctrl+Shift+1\"\n",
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

/// Whether `toml` is a valid Theme file according to the config file's
/// schema's `$defs.ThemeFile`.
fn theme_schema_accepts(toml: &str) -> bool {
    let mut schema = config::schema();
    schema["$ref"] = json!("#/$defs/ThemeFile");
    for key in ["properties", "additionalProperties", "type", "required"] {
        schema.as_object_mut().unwrap().remove(key);
    }
    let validator = jsonschema::draft202012::new(&schema).expect("a valid JSON Schema");
    let instance: Value = toml::from_str(toml).expect("TOML");
    validator.is_valid(&instance)
}

#[test]
fn the_schema_describes_toml_theme_files_and_agrees_with_the_reader() {
    let schema = config::schema();
    let theme_file = &schema["$defs"]["ThemeFile"];
    assert_eq!(theme_file["required"], json!(["background", "foreground"]));
    assert!(theme_file["properties"]["chrome"]["properties"]["tab-strip"].is_object());
    let description = schema["properties"]["theme"]["description"]
        .as_str()
        .unwrap();
    assert!(description.contains("themes folder"), "{description}");
    assert!(description.contains("ThemeFile"), "{description}");

    let samples = [
        "background = \"#300000\"\nforeground = \"#ffffff\"\n",
        "background = \"#300000\"\nforeground = \"#ffffff\"\nappearance = \"light\"\n\
         [palette]\n1 = \"#ff0000\"\n255 = \"#eeeeee\"\n[chrome]\ntab-strip = \"#200000\"\n",
        "background = \"#300000\"\n",
        "background = \"#300000\"\nforeground = \"white\"\n",
        "background = \"#300000\"\nforeground = \"#ffffff\"\n[palette]\n256 = \"#000000\"\n",
        "background = \"#300000\"\nforeground = \"#ffffff\"\ncursor-color = \"#ffffff\"\n",
        "background = \"#300000\"\nforeground = \"#ffffff\"\n[chrome]\ntabs = \"#000000\"\n",
        "background = \"#300000\"\nforeground = \"#ffffff\"\nappearance = \"dim\"\n",
    ];
    for sample in samples {
        assert_eq!(
            theme_schema_accepts(sample),
            neno_theme::read_toml_theme("Sample", sample).is_ok(),
            "{sample}"
        );
    }
}
