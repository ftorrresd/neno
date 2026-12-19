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
             {path}:3:1: error: hosts.web.hostname: unknown field `hostname`, expected one of `address`, `user`, `port`, `identity-file`, `clipboard-write`, `theme`\n\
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
fn config_check_reports_ssh_settings_of_the_local_host_on_their_lines() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config(
        "[hosts.local]\n\
         theme = \"Catppuccin Latte\"\n\
         address = \"desk.example.com\"\n\
         user = \"me\"\n\
         port = 2222\n\
         identity-file = \"~/.ssh/id_ed25519\"\n\
         clipboard-write = false\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = stdout(&output);
    let path = path.display();
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(lines.len(), 4, "{report}");
    for (line, (number, key)) in lines.iter().zip([
        (3, "address"),
        (4, "user"),
        (5, "port"),
        (6, "identity-file"),
    ]) {
        assert!(
            line.starts_with(&format!(
                "{path}:{number}:1: error: hosts.local.{key}: `local` is the Local Host, \
                 this computer, reached without SSH"
            )),
            "{report}"
        );
    }
}

#[test]
fn config_check_accepts_the_local_hosts_theme_clipboard_writes_and_recipes() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config(
        r#"[hosts.local]
theme = "Catppuccin Latte"
clipboard-write = false

[recipes.notes]
host = "local"

[[recipes.notes.tabs]]
name = "edit"
directory = "~/notes"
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
fn config_check_warns_that_the_local_host_shadows_an_ssh_config_alias() {
    let sandbox = Sandbox::new();
    sandbox.write_home_file(
        ".ssh/config",
        "Host dev\nHost local\n    HostName 10.0.0.9\n",
    );
    let path = sandbox.write_config("[hosts.dev]\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(0), "a warning: {output:?}");
    assert_eq!(
        stdout(&output),
        format!(
            "{}: warning: hosts.local: ~/.ssh/config has a `Host local` alias, which neno \
             never connects to: `local` is the Local Host, this computer. To reach that \
             alias's host, give the alias another name\n",
            path.display()
        )
    );
}

/// Installs a font in the sandbox's own font folder
/// (`~/.local/share/fonts`, which fonts.conf lists as `<dir
/// prefix="xdg">fonts</dir>`): neno's embedded regular face, renamed
/// to the family `NenoUserFonts Nerd Font Mono` so that it is found only
/// there. (The name table holds the name in ASCII and UTF-16; a name of
/// the same length keeps the file valid.)
fn install_user_font(sandbox: &Sandbox) -> &'static str {
    let font = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../neno-render/fonts/JetBrainsMonoNerdFontMono-Regular.ttf");
    let mut bytes = std::fs::read(font).unwrap();
    let utf16 =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let mut renamed = 0;
    for (from, to) in [
        (b"JetBrainsMono".to_vec(), b"NenoUserFonts".to_vec()),
        (utf16("JetBrainsMono"), utf16("NenoUserFonts")),
    ] {
        let mut at = 0;
        while let Some(found) = bytes[at..].windows(from.len()).position(|w| w == from) {
            let start = at + found;
            bytes[start..start + to.len()].copy_from_slice(&to);
            at = start + to.len();
            renamed += 1;
        }
    }
    assert!(renamed > 0, "the font's name table has changed");
    let dir = sandbox.home.join(".local/share/fonts");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("NenoUserFonts-Regular.ttf"), bytes).unwrap();
    "NenoUserFonts Nerd Font Mono"
}

#[test]
fn config_check_warns_about_a_font_family_that_is_not_installed() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("[font]\nsize = 13\nfamily = \"No Such Font Family\"\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(
        output.status.success(),
        "a warning isn't an error: {output:?}"
    );
    assert_eq!(
        stdout(&output),
        format!(
            "{}:3:10: warning: font.family: no font family \"No Such Font Family\" is \
             installed, so neno uses its own font, JetBrainsMono Nerd Font Mono \
             (`neno config fonts` lists the families it finds)\n",
            path.display()
        )
    );
}

#[test]
fn config_check_finds_fonts_in_the_users_font_folder() {
    let sandbox = Sandbox::new();
    let family = install_user_font(&sandbox);
    let path = sandbox.write_config(&format!(
        "[font]\nfamily = \"{}\"\nsize = 10.5\n",
        family.to_lowercase()
    ));

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", path.display())
    );
}

#[test]
fn config_check_reports_a_bad_font_size() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("[font]\nsize = 2\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!(
            "{}:2:8: error: font.size: invalid value: integer `2`, expected a size in \
             points from 4 to 144\n",
            path.display()
        )
    );
}

#[test]
fn config_fonts_lists_the_families_neno_finds() {
    let sandbox = Sandbox::new();
    let family = install_user_font(&sandbox);

    let output = run(&mut sandbox.neno(&["config", "fonts"]));

    assert!(output.status.success(), "{output:?}");
    let families: Vec<String> = stdout(&output).lines().map(str::to_owned).collect();
    assert!(
        families.iter().any(|f| f == "JetBrainsMono Nerd Font Mono"),
        "the built-in font: {families:?}"
    );
    assert!(families.iter().any(|f| f == family), "{families:?}");
    assert!(families.is_sorted(), "{families:?}");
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

/// An old ID of a renamed command still binds it, and `neno config check`
/// names the new ID, with the old one's line. No built-in command has been
/// renamed yet (the warning itself is tested on a registry of its own in
/// neno-client-core's `config::keys`), so this checks every alias the
/// moment one is added.
#[test]
fn config_check_suggests_the_new_id_for_an_old_one() {
    let registry = neno_commands::Registry::builtin();
    for command in registry.commands() {
        for alias in command.aliases() {
            let sandbox = Sandbox::new();
            let path = sandbox.write_config(&format!("[keys]\n\"{alias}\" = \"Alt+F12\"\n"));

            let output = run(&mut sandbox.neno(&["config", "check"]));

            assert!(output.status.success(), "an old ID still works: {output:?}");
            let id = command.id();
            assert_eq!(
                stdout(&output),
                format!(
                    "{}:2:1: warning: keys.\"{alias}\": this is an old ID of `{id}`: write `{id}` instead\n",
                    path.display()
                )
            );
        }
    }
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

#[test]
fn config_check_reports_a_theme_that_does_not_exist() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("bold-is-bright = true\ntheme = \"Tokyonight\"\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(0), "a warning: {output:?}");
    assert_eq!(
        stdout(&output),
        format!(
            "{}:2:9: warning: theme: there is no Theme named \"Tokyonight\" (did you mean \
             \"Tokyo Night\"?), so Tokyo Night draws instead; `neno config schema` lists \
             the bundled Themes\n",
            path.display()
        )
    );
}

#[test]
fn config_check_accepts_a_bundled_theme_in_any_case() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("theme = \"catppuccin mocha\"\nbold-is-bright = false\n");

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", path.display())
    );
}

#[test]
fn config_check_accepts_a_theme_of_the_themes_folder() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("theme = \"prod red\"\n");
    sandbox.write_in_config_dir(
        Path::new("themes/Prod Red.toml"),
        "background = \"#300000\"\nforeground = \"#ffd0d0\"\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", path.display())
    );
}

#[test]
fn config_check_reports_errors_in_toml_themes_with_their_lines() {
    let sandbox = Sandbox::new();
    sandbox.write_config("theme = \"Prod Red\"\n");
    let theme = sandbox.write_in_config_dir(
        Path::new("themes/Prod Red.toml"),
        "# production\nbackground = \"#300000\"\nforeground = \"pink\"\ncursor-color = \"#ffffff\"\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let out = stdout(&output);
    let theme = theme.display();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(
        lines[0].starts_with(&format!("{theme}:3: error: ")),
        "{out}"
    );
    assert!(
        lines[1].starts_with(&format!("{theme}:4: error: ")),
        "{out}"
    );
    assert!(lines[1].contains("cursor"), "{out}");
}

#[test]
fn config_check_warns_about_keys_neno_ignores_in_ghostty_theme_files() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("theme = \"Night Owl\"\n");
    let theme = sandbox.write_in_config_dir(
        Path::new("themes/Night Owl"),
        "background = #011627\nforeground = #d6deeb\nfont-family = Iosevka\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    let out = stdout(&output);
    assert!(
        out.starts_with(&format!("{}:3: warning: ", theme.display())),
        "{out}"
    );
    assert!(out.contains("font-family"), "{out}");
    assert!(!out.contains("no problems found"), "{out}");
    let _ = path;
}

#[test]
fn config_check_warns_about_explicit_chrome_colours_below_readable_contrast() {
    let sandbox = Sandbox::new();
    sandbox.write_config("");
    let theme = sandbox.write_in_config_dir(
        Path::new("themes/Murky.toml"),
        "background = \"#202020\"\nforeground = \"#e0e0e0\"\n\
         [chrome]\ntab-strip = \"#606060\"\ntab-text = \"#707070\"\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    let out = stdout(&output);
    assert!(
        out.starts_with(&format!("{}:5: warning: ", theme.display())),
        "{out}"
    );
    assert!(out.contains("4.5:1"), "{out}");
}

#[test]
fn config_check_lets_a_user_theme_replace_a_bundled_one() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("theme = \"Dracula\"\n");
    sandbox.write_in_config_dir(
        Path::new("themes/dracula.toml"),
        "background = \"#300000\"\nforeground = \"#ffd0d0\"\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("{}: no problems found\n", path.display())
    );
}

#[test]
fn config_check_checks_theme_files_without_a_config_file() {
    let sandbox = Sandbox::new();
    let theme = sandbox.write_in_config_dir(
        Path::new("themes/Broken.toml"),
        "background = \"#300000\"\n",
    );

    let output = run(&mut sandbox.neno(&["config", "check"]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let out = stdout(&output);
    assert!(
        out.contains("doesn't exist: neno uses its defaults"),
        "{out}"
    );
    assert!(
        out.contains(&format!("{}: error: ", theme.display())),
        "{out}"
    );
}

#[test]
fn config_schema_describes_toml_theme_files() {
    let sandbox = Sandbox::new();

    let output = run(&mut sandbox.neno(&["config", "schema"]));

    let schema: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    let theme_file = &schema["$defs"]["ThemeFile"];
    assert!(
        theme_file["properties"]["chrome"].is_object(),
        "{theme_file}"
    );
    assert!(
        theme_file["properties"]["appearance"].is_object(),
        "{theme_file}"
    );
}
