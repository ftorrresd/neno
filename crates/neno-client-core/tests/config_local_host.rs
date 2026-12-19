//! The Local Host in the config file (ADR 0019): `local` is a reserved Host
//! name. `[hosts.local]` may set what makes sense without SSH, SSH settings
//! there are errors, an ssh_config alias called `local` is shadowed, and
//! Recipes can open Tabs on it. `neno config check` reports the same
//! (`crates/neno/tests/config_cli.rs`).

use neno_client_core::config::{CheckContext, Config, Host, LOCAL_HOST, Severity};

fn parse(text: &str, context: &CheckContext) -> (Config, Vec<(Option<usize>, String)>) {
    match Config::parse(text, context) {
        Ok(parsed) => (
            parsed.config,
            parsed
                .warnings
                .iter()
                .map(|warning| {
                    assert_eq!(warning.severity, Severity::Warning);
                    (warning.location.map(|at| at.line), warning.message.clone())
                })
                .collect(),
        ),
        Err(invalid) => panic!("invalid config: {invalid:?}"),
    }
}

/// Every problem in `text` as `(line, message)`; panics if it is valid.
fn errors(text: &str) -> Vec<(usize, String)> {
    let invalid =
        Config::parse(text, &CheckContext::default()).expect_err("the config should be invalid");
    invalid
        .errors()
        .map(|problem| {
            (
                problem.location.expect("a line number").line,
                problem.message.clone(),
            )
        })
        .collect()
}

fn with_aliases(aliases: &[&str]) -> CheckContext {
    CheckContext {
        ssh_aliases: aliases.iter().map(|alias| (*alias).to_owned()).collect(),
        ..CheckContext::default()
    }
}

#[test]
fn hosts_local_sets_the_local_hosts_theme_and_clipboard_writes() {
    let (config, warnings) = parse(
        "[hosts.local]\ntheme = \"Catppuccin Latte\"\nclipboard-write = false\n",
        &CheckContext::default(),
    );

    assert!(warnings.is_empty(), "{warnings:?}");
    let local = config.host(LOCAL_HOST).expect("the Local Host's entry");
    assert!(local.is_local());
    assert_eq!(
        *local,
        Host {
            clipboard_write: false,
            theme: Some("Catppuccin Latte".into()),
            ..Host::local()
        }
    );
    assert_eq!(config.theme_name_for(LOCAL_HOST), "Catppuccin Latte");
}

#[test]
fn ssh_settings_under_hosts_local_are_errors_on_their_lines() {
    let errors = errors(
        "[hosts.local]\n\
         address = \"desk.example.com\"\n\
         user = \"me\"\n\
         port = 2222\n\
         identity-file = \"~/.ssh/id_ed25519\"\n\
         theme = \"Catppuccin Latte\"\n",
    );

    let lines: Vec<usize> = errors.iter().map(|(line, _)| *line).collect();
    assert_eq!(lines, [2, 3, 4, 5], "{errors:?}");
    for ((_, message), key) in errors
        .iter()
        .zip(["address", "user", "port", "identity-file"])
    {
        assert!(
            message.starts_with(&format!("hosts.local.{key}: ")),
            "{message}"
        );
        assert!(message.contains("without SSH"), "{message}");
    }
}

#[test]
fn an_ssh_config_alias_called_local_is_shadowed_with_a_warning() {
    // Without `[hosts.local]`: the warning has no line of the file.
    let (_, warnings) = parse("", &with_aliases(&["dev", LOCAL_HOST]));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let (line, message) = &warnings[0];
    assert_eq!(*line, None);
    assert!(message.contains("`Host local`"), "{message}");
    assert!(message.contains("~/.ssh/config"), "{message}");

    // With it: at its table.
    let (_, warnings) = parse(
        "theme = \"Nord\"\n\n[hosts.local]\nclipboard-write = false\n",
        &with_aliases(&[LOCAL_HOST]),
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].0, Some(3));

    // Other aliases are fine.
    let (_, warnings) = parse("", &with_aliases(&["dev", "localhost"]));
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn recipes_open_tabs_on_the_local_host() {
    let (config, warnings) = parse(
        r#"
[recipes.notes]
host = "local"

[[recipes.notes.tabs]]
name = "edit"
directory = "~/notes"

[recipes.mixed]
[[recipes.mixed.tabs]]
name = "here"
host = "local"
"#,
        &CheckContext::default(),
    );

    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(config.recipe("notes").unwrap().tabs[0].host, LOCAL_HOST);
    assert_eq!(config.recipe("mixed").unwrap().tabs[0].host, LOCAL_HOST);
}

#[test]
fn other_spellings_of_local_are_ssh_hosts_with_a_warning() {
    // Host names are case-sensitive: `[hosts.Local]` is a Host reached
    // over SSH, and a Recipe naming it opens there, not on the Local Host.
    let (config, warnings) = parse(
        r#"[hosts.Local]
address = "10.0.0.9"

[recipes.notes]
host = "Local"

[[recipes.notes.tabs]]
name = "edit"
host = "LOCAL"
"#,
        &with_aliases(&["LOCAL"]),
    );

    let local = config.host("Local").expect("an SSH Host");
    assert!(!local.is_local());
    assert_eq!(config.recipe("notes").unwrap().tabs[0].host, "LOCAL");
    let lines: Vec<Option<usize>> = warnings.iter().map(|(line, _)| *line).collect();
    assert_eq!(lines, [Some(1), Some(5), Some(9)], "{warnings:?}");
    for (_, message) in &warnings {
        assert!(
            message.contains("Host names are case-sensitive")
                && message.contains("`local` is the Local Host"),
            "{message}"
        );
    }
}
