//! The config file (`neno_client_core::config`): checked like `neno config
//! check` and every reload check it, and edited like the Add host form and
//! the Theme picker edit it.
//!
//! Input: the file. A file that isn't UTF-8 can't be read at all, so only
//! UTF-8 reaches the parser. Every problem reported must point inside the
//! file.

use std::path::PathBuf;

use neno_client_core::config::{CheckContext, Config, ConfigEdit, Diagnostic, Host};

use crate::scratch::Scratch;

pub fn run(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let context = CheckContext {
        // `local` is shadowed by the Local Host: a warning.
        ssh_aliases: ["dev".to_owned(), "build-box".to_owned(), "local".to_owned()].into(),
        ssh_config_problem: None,
        font_families: Some(["DejaVu Sans Mono".to_owned()].into()),
        user_themes: ["Prod Red".to_owned()].into(),
    };
    let lines = text.lines().count().max(1);
    let check = |diagnostic: &Diagnostic| {
        let _ = diagnostic.to_string();
        if let Some(location) = diagnostic.location {
            assert!(
                (1..=lines + 1).contains(&location.line) && location.column >= 1,
                "a problem at {location:?}, outside a file of {lines} lines: {diagnostic}"
            );
        }
    };
    match Config::parse(text, &context) {
        Ok(parsed) => {
            parsed.warnings.iter().for_each(check);
            for host in &parsed.config.hosts {
                let _ = host.destination();
            }
            for recipe in &parsed.config.recipes {
                assert!(!recipe.tabs.is_empty(), "a Recipe without Tabs");
            }
            if let Some(size) = parsed.config.font.size {
                assert!((4.0..=144.0).contains(&size), "a font size of {size}");
            }
        }
        Err(invalid) => {
            assert!(
                invalid.errors().count() > 0,
                "an invalid file without errors"
            );
            invalid.diagnostics.iter().for_each(check);
        }
    }

    let dir = Scratch::new();
    let path = dir.write("config.toml", data);
    if let Ok(mut edit) = ConfigEdit::open(path) {
        edit.set_host(&Host {
            name: "dev".to_owned(),
            address: Some("10.0.0.7".to_owned()),
            user: Some("neno".to_owned()),
            port: Some(2222),
            identity_file: Some(PathBuf::from("~/.ssh/id_ed25519")),
            clipboard_write: false,
            theme: None,
        });
        edit.set(&["hosts", "build-box", "port"], 22);
        edit.remove(&["hosts", "web", "user"]);
        let _ = Config::parse(&edit.text(), &context);
    }
}

/// The config files in the configuration skill's examples.
fn skill_examples() -> Vec<String> {
    let mut examples = Vec::new();
    for page in [
        include_str!("../../../skills/neno-config/SKILL.md"),
        include_str!("../../../skills/neno-config/recipes.md"),
    ] {
        let mut lines = page.lines();
        while let Some(line) = lines.next() {
            if line.starts_with("```toml") {
                let block: Vec<&str> = lines
                    .by_ref()
                    .take_while(|l| !l.starts_with("```"))
                    .collect();
                examples.push(block.join("\n") + "\n");
            }
        }
    }
    examples
}

pub fn seeds() -> Vec<Vec<u8>> {
    let mut seeds: Vec<Vec<u8>> = skill_examples()
        .into_iter()
        .map(String::into_bytes)
        .collect();
    seeds.extend(
        [
            "",
            "# comments only\n",
            r#"[hosts.web]
address = "web.example.com" # the front end
user = "deploy"
port = 2222
identity-file = "~/.ssh/deploy_ed25519"

[hosts.dev]

[hosts."my box"]
address = "192.168.1.20"
"#,
            r#"[recipes.api]
host = "dev"

[[recipes.api.tabs]]
name = "server"
directory = "~/src/api"
commands = ["cargo run", "echo started"]
focus = true

[[recipes.api.tabs]]
name = "logs"
host = "build-box"
"#,
            // Mistakes of every kind: unknown keys, bad values, a Recipe
            // naming a Host nobody knows, a syntax error.
            r#"[hosts.web]
port = 70000
adress = "typo"
user = 7

[recipes."bad name"]
tabs = []

[recipes.ok]
[[recipes.ok.tabs]]
name = "a"
host = "nowhere"
commands = ["two\nlines"]
"#,
            // The Local Host: SSH settings are errors, Recipes can name it.
            r#"[hosts.local]
theme = "Prod Red"
clipboard-write = false
address = "localhost"
user = "me"
port = 22
identity-file = "~/.ssh/id"

[recipes.here]
host = "local"
[[recipes.here.tabs]]
name = "a"
"#,
            "[font]\nfamily = \"dejavu sans mono\"\nsize = 10.5\n",
            "[font]\nfamily = \" Fira\\u0007 \"\nsize = nan\nweight = 1\n",
            "[hosts.web\nport = 22\n",
            "hosts.web.port = 22\nhosts = 1\n",
            "[hosts]\nweb = { port = 22, user = \"x\" }\n[[hosts.web]]\n",
        ]
        .map(|text| text.as_bytes().to_vec()),
    );
    seeds
}
