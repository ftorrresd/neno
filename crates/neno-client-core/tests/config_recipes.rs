//! Recipes in the config file (ADR 0017): what `Config::parse` reads, and
//! the problems it reports with line numbers. The same checks run in
//! `neno config check` (`crates/neno/tests/config_cli.rs`).

use neno_client_core::config::{CheckContext, Config, Recipe, RecipeTab};

fn parse(text: &str) -> Config {
    match Config::parse(text, &CheckContext::default()) {
        Ok(parsed) => {
            assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
            parsed.config
        }
        Err(invalid) => panic!("invalid config: {invalid:?}"),
    }
}

#[test]
fn a_recipe_is_read_with_its_tabs_in_order() {
    let config = parse(
        r#"
[hosts.dev]
[hosts.web]
address = "web.example.com"

[recipes.api]
host = "dev"

[[recipes.api.tabs]]
name = "server"
directory = "~/src/api"
commands = ["source .venv/bin/activate", "make run"]

[[recipes.api.tabs]]
name = "logs"
host = "web"
commands = ["tail -F /var/log/api.log"]
focus = true

[[recipes.api.tabs]]
name = "shell"

[recipes.morning]
[[recipes.morning.tabs]]
name = "mail"
host = "web"
"#,
    );

    assert_eq!(
        config.recipes,
        vec![
            Recipe {
                name: "api".into(),
                tabs: vec![
                    RecipeTab {
                        name: "server".into(),
                        host: "dev".into(),
                        directory: Some("~/src/api".into()),
                        commands: vec!["source .venv/bin/activate".into(), "make run".into()],
                        focus: false,
                    },
                    RecipeTab {
                        name: "logs".into(),
                        host: "web".into(),
                        directory: None,
                        commands: vec!["tail -F /var/log/api.log".into()],
                        focus: true,
                    },
                    RecipeTab {
                        name: "shell".into(),
                        host: "dev".into(),
                        directory: None,
                        commands: vec![],
                        focus: false,
                    },
                ],
            },
            Recipe {
                name: "morning".into(),
                tabs: vec![RecipeTab {
                    name: "mail".into(),
                    host: "web".into(),
                    directory: None,
                    commands: vec![],
                    focus: false,
                }],
            },
        ]
    );
    assert_eq!(config.recipe("morning").unwrap().tabs[0].name, "mail");
    assert!(config.recipe("nope").is_none());
}

/// Every problem in `text` as `(line, message)`; panics if it is valid.
fn problems(text: &str) -> Vec<(usize, String)> {
    let invalid =
        Config::parse(text, &CheckContext::default()).expect_err("the config should be invalid");
    invalid
        .diagnostics
        .iter()
        .map(|problem| {
            (
                problem.location.expect("a line number").line,
                problem.message.clone(),
            )
        })
        .collect()
}

#[test]
fn a_recipe_defined_twice_is_named_where_it_is_defined_again() {
    let problems = problems(
        "[hosts.dev]\n\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\n\n[recipes.api]\nhost = \"dev\"\n",
    );

    assert_eq!(problems, [(8, "duplicate key `api`".to_owned())]);
}

#[test]
fn commands_are_one_line_each_and_a_recipe_has_tabs() {
    // The worker types each command and waits for the next prompt, so a
    // line break inside one would run the next line too early.
    let problems = problems(
        r#"[hosts.dev]

[recipes.api]
host = "dev"
tabs = []

[recipes.web]
host = "dev"
[[recipes.web.tabs]]
name = "server"
directory = ""
commands = ["make build\nmake run", "  ", "make\ttest", "make run"]
"#,
    );

    assert_eq!(
        problems,
        [
            (5, "recipes.api.tabs: a Recipe needs at least one Tab".to_owned()),
            (11, "recipes.web.tabs[0].directory: the path is empty".to_owned()),
            (
                12,
                "recipes.web.tabs[0].commands[0]: a command can't contain line breaks, tabs or other \
                 control characters: put each command in its own string"
                    .to_owned()
            ),
            (12, "recipes.web.tabs[0].commands[1]: a command can't be blank".to_owned()),
            (
                12,
                "recipes.web.tabs[0].commands[2]: a command can't contain line breaks, tabs or other \
                 control characters: put each command in its own string"
                    .to_owned()
            ),
        ]
    );
}

#[test]
fn a_tab_has_no_environment_variables() {
    let problems = problems(
        "[hosts.dev]\n[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"a\"\nenv = { A = \"1\" }\n",
    );

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].0, 6);
    assert!(
        problems[0]
            .1
            .starts_with("recipes.api.tabs[0].env: unknown field `env`"),
        "{problems:?}"
    );
}
