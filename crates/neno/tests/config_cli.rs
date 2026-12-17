//! `neno config path|check|schema` (Seam 3): the real binary, run with no
//! display and its own home and XDG directories.

mod common;

use std::path::Path;

use common::{Sandbox, run, stdout};

#[test]
fn config_path_is_in_the_xdg_config_home() {
    let sandbox = Sandbox::new();
    let config_home = sandbox.home.join("xdg-config");

    let output = run(sandbox
        .neno(&["config", "path"])
        .env("XDG_CONFIG_HOME", &config_home));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}\n", config_home.join("neno/config.toml").display())
    );
}

#[test]
fn config_path_defaults_to_dot_config_in_the_home_directory() {
    let sandbox = Sandbox::new();

    let output = run(&mut sandbox.neno(&["config", "path"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        Path::new(stdout(&output).trim_end()),
        sandbox.home.join(".config/neno/config.toml")
    );
}

#[test]
fn config_check_accepts_a_valid_file() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config(
        "# My Hosts\n[hosts.dev]\n\n[hosts.web]\naddress = \"web.example.com\"\nport = 2222\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", path.display())
    );
}

#[test]
fn config_check_reports_every_error_with_its_line_and_column() {
    let sandbox = Sandbox::new();
    let path = sandbox
        .write_config("[hosts.web]\nport = 0\nhostname = \"web\"\n\n[hosts.\"my server\"]\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let path = path.display();
    assert_eq!(
        stdout(&output),
        format!(
            "{path}:2:8: error: hosts.web.port: invalid value: integer `0`, expected a port number from 1 to 65535\n\
             {path}:3:1: error: hosts.web.hostname: unknown field `hostname`, expected one of `address`, `user`, `port`, `identity-file`\n\
             {path}:5:8: error: hosts.\"my server\": this name isn't a host name or ~/.ssh/config alias, so the Host needs an `address`\n"
        )
    );
}

#[test]
fn config_check_reports_a_syntax_error() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("[hosts.web]\naddress = web\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = stdout(&output);
    assert!(
        report.starts_with(&format!("{}:2:11: error: ", path.display())),
        "{report}"
    );
    assert_eq!(report.lines().count(), 1, "{report}");
}

#[test]
fn config_check_without_a_config_file_means_defaults() {
    let sandbox = Sandbox::new();

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!(
            "{} doesn't exist: neno uses its defaults\n",
            sandbox.home.join(".config/neno/config.toml").display()
        )
    );
}

#[test]
fn config_check_checks_the_file_it_is_given() {
    let sandbox = Sandbox::new();
    sandbox.write_config("not valid = = =\n");
    let other = sandbox.home.join("example.toml");
    std::fs::write(&other, "[hosts.dev]\n").unwrap();

    let output = run(&mut sandbox.neno(&["config", "check", other.to_str().unwrap()]));
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", other.display())
    );

    let missing = sandbox.home.join("missing.toml");
    let output = run(&mut sandbox.neno(&["config", "check", missing.to_str().unwrap()]));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains(&format!("cannot read {}", missing.display())),
        "{error}"
    );
}

#[test]
fn config_schema_prints_the_config_files_json_schema() {
    let sandbox = Sandbox::new();

    let output = run(&mut sandbox.neno(&["config", "schema"]));

    assert!(output.status.success(), "{output:?}");
    let schema: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(schema, neno_client_core::config::schema());
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert!(schema["properties"]["hosts"].is_object());
    assert!(schema["properties"]["recipes"].is_object());
    assert!(schema["$defs"]["RecipeTab"]["properties"]["commands"].is_object());
}

#[test]
fn config_check_accepts_recipes_on_configured_hosts_and_ssh_config_aliases() {
    let sandbox = Sandbox::new();
    sandbox.write_home_file(".ssh/config", "Host dev\n    HostName dev.example.com\n");
    let path = sandbox.write_config(
        r#"[hosts.web]
address = "web.example.com"

[recipes.api]
host = "dev"

[[recipes.api.tabs]]
name = "server"
directory = "~/src/api"
commands = ["source .venv/bin/activate", "make run"]
focus = true

[[recipes.api.tabs]]
name = "logs"
host = "web"
commands = ["tail -F /var/log/api.log"]
"#,
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", path.display())
    );
}

#[test]
fn config_check_reports_every_problem_in_recipes_with_its_line_and_column() {
    let sandbox = Sandbox::new();
    sandbox.write_home_file(".ssh/config", "Host dev\nHost *.corp\n");
    let path = sandbox.write_config(
        r#"[hosts.web]

[recipes.api]
host = "build.corp"

[[recipes.api.tabs]]
name = "server"
host = "dev"
focus = true

[[recipes.api.tabs]]
name = "server"
host = "db"
focus = true

[recipes."my recipe"]
[[recipes."my recipe".tabs]]
name = "two words"
host = "web"

[recipes.lonely]
[[recipes.lonely.tabs]]
name = "shell"
"#,
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let path = path.display();
    assert_eq!(
        stdout(&output),
        format!(
            "{path}:4:8: error: recipes.api.host: there is no Host `build.corp`: add a `[hosts.\"build.corp\"]` table, or a `Host build.corp` alias to ~/.ssh/config\n\
             {path}:12:8: error: recipes.api.tabs[1].name: tabs[0] has this name already: each Tab of a Recipe needs its own name\n\
             {path}:13:8: error: recipes.api.tabs[1].host: there is no Host `db`: add a `[hosts.db]` table, or a `Host db` alias to ~/.ssh/config\n\
             {path}:14:9: error: recipes.api.tabs[1].focus: tabs[0] is focused already: only one Tab of a Recipe can be\n\
             {path}:16:10: error: recipes.\"my recipe\": a Recipe's name can use only ASCII letters, digits, `-` and `_`\n\
             {path}:18:8: error: recipes.\"my recipe\".tabs[0].name: a Tab's name can use only ASCII letters, digits, `-` and `_`\n\
             {path}:22:1: error: recipes.lonely.tabs[0]: the Tab `shell` has no `host`, and the Recipe has no `host` for its Tabs\n"
        )
    );
}

#[test]
fn config_check_reports_a_recipe_defined_twice() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config(
        "[hosts.dev]\n\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\n\n[recipes.api]\nhost = \"dev\"\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = stdout(&output);
    assert!(
        report.starts_with(&format!("{}:8:", path.display())),
        "{report}"
    );
    assert!(report.contains("error: duplicate key `api`"), "{report}");
}

#[test]
fn config_check_says_when_ssh_config_could_not_be_read() {
    let sandbox = Sandbox::new();
    sandbox.write_home_file(".ssh/config", "Host dev\n    Port twenty-two\n");
    sandbox.write_config("[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = stdout(&output);
    assert!(
        report.contains(":2:8: error: recipes.api.host: there is no Host `dev`"),
        "{report}"
    );
    assert!(
        report.contains(&format!(
            "{} is not valid ssh_config",
            sandbox.home.join(".ssh/config").display()
        )),
        "{report}"
    );
}

#[test]
fn config_check_reports_a_key_bound_twice_and_unknown_command_ids() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config(
        "[keys]\n\"palette.open\" = \"Ctrl+Shift+T\"\n\"tab.nwe\" = []\nsession.zap = \"Alt+Z\"\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let path = path.display();
    assert_eq!(
        stdout(&output),
        format!(
            "{path}:2:18: error: keys.\"palette.open\": Ctrl+Shift+T is bound to more than one command: \
             palette.open and tab.new (its default key; `\"tab.new\" = []` unbinds it); a key can run only one command\n\
             {path}:3:1: error: keys.\"tab.nwe\": no command has this ID (did you mean `tab.new`?); \
             `neno config schema` lists every command ID\n\
             {path}:4:1: error: keys.session.zap: no command has this ID; \
             `neno config schema` lists every command ID\n"
        )
    );
}

#[test]
fn config_check_accepts_key_bindings() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config(
        "[keys]\n\"palette.open\" = \"Ctrl+P\"\ntab.new = []\n\"clipboard.paste\" = [\"Ctrl+Shift+V\", \"Shift+Insert\"]\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", path.display())
    );
}

#[test]
fn config_schema_lists_every_command_id() {
    let sandbox = Sandbox::new();

    let output = run(&mut sandbox.neno(&["config", "schema"]));

    assert!(output.status.success(), "{output:?}");
    let schema: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    let keys = &schema["properties"]["keys"]["properties"];
    let registry = neno_commands::Registry::builtin();
    for command in registry.commands() {
        assert!(keys[command.id().as_str()].is_object(), "{}", command.id());
        for alias in command.aliases() {
            assert!(keys[alias.as_str()].is_object(), "{alias}");
        }
    }
    for id in [
        "palette.open",
        "tab.new",
        "session.take_control",
        "theme.choose",
    ] {
        assert!(keys[id]["description"].is_string(), "{id}");
    }
}
