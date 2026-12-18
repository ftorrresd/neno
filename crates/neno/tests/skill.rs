//! The configuration skill (ADR 0013): `neno skill install` (Seam 3, the
//! real binary with its own home directory), and the skill being a
//! standard `SKILL.md`. Its examples are checked in `skill_examples.rs`.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::{Sandbox, run, stderr, stdout};

/// `skills/neno-config/` in the repository: what neno embeds.
fn skill_in_repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/neno-config")
}

/// Every file under `dir`, by its path relative to `dir`, with its bytes.
fn files_under(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, files);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                files.insert(path.strip_prefix(root).unwrap().to_owned(), bytes);
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(dir, dir, &mut files);
    files
}

/// Fails unless `installed` holds exactly the repository's skill.
fn assert_is_the_skill(installed: &Path) {
    let expected = files_under(&skill_in_repository());
    assert!(expected.contains_key(Path::new("SKILL.md")));
    let actual = files_under(installed);
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>(),
        "the files of the installed skill (add new skill files to FILES in src/skill.rs)"
    );
    for (path, bytes) in &expected {
        assert!(
            &actual[path] == bytes,
            "{} differs from the repository's",
            path.display()
        );
    }
}

#[test]
fn skill_install_dir_puts_the_skill_in_that_skills_folder() {
    let sandbox = Sandbox::new();
    let skills = sandbox.home.join("agents/skills");

    let output = run(&mut sandbox.neno(&["skill", "install", "--dir", skills.to_str().unwrap()]));

    assert!(output.status.success(), "{output:?}");
    let installed = skills.join("neno-config");
    assert_is_the_skill(&installed);
    assert_eq!(
        stdout(&output),
        format!(
            "installed the neno-config skill in {}\n",
            installed.display()
        )
    );
}

#[test]
fn skill_install_puts_the_skill_in_claude_codes_skills_folder() {
    let sandbox = Sandbox::new();

    let output = run(&mut sandbox.neno(&["skill", "install"]));

    assert!(output.status.success(), "{output:?}");
    let installed = sandbox.home.join(".claude/skills/neno-config");
    assert_is_the_skill(&installed);
    assert_eq!(
        stdout(&output),
        format!(
            "installed the neno-config skill in {}\n",
            installed.display()
        )
    );
}

#[test]
fn skill_install_replaces_an_older_copy() {
    let sandbox = Sandbox::new();
    let installed = sandbox.home.join(".claude/skills/neno-config");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::write(installed.join("SKILL.md"), "an older neno's skill\n").unwrap();

    let output = run(&mut sandbox.neno(&["skill", "install"]));

    assert!(output.status.success(), "{output:?}");
    assert_is_the_skill(&installed);
}

#[test]
fn skill_install_without_a_home_directory_needs_dir() {
    let sandbox = Sandbox::new();

    let output = run(sandbox.neno(&["skill", "install"]).env_remove("HOME"));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr(&output).contains("--dir"), "{output:?}");
    assert_eq!(stdout(&output), "");
}

#[test]
fn skill_install_reports_a_folder_it_cannot_write() {
    let sandbox = Sandbox::new();
    let not_a_folder = sandbox.home.join("file");
    std::fs::write(&not_a_folder, "").unwrap();

    let output =
        run(&mut sandbox.neno(&["skill", "install", "--dir", not_a_folder.to_str().unwrap()]));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stderr(&output).contains(&format!(
            "cannot install the neno-config skill in {}",
            not_a_folder.display()
        )),
        "{output:?}"
    );
}

fn skill_md() -> String {
    std::fs::read_to_string(skill_in_repository().join("SKILL.md")).unwrap()
}

/// A standard SKILL.md (agentskills.io/specification), readable by Claude
/// Code, Codex and other coding agents: YAML frontmatter whose `name` is
/// its folder's name and whose `description` says when to use it.
#[test]
fn the_skill_is_a_standard_skill_md() {
    let text = skill_md();
    let (frontmatter, body) = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .expect("SKILL.md starts with YAML frontmatter between --- lines");
    let fields: BTreeMap<&str, &str> = frontmatter
        .lines()
        .map(|line| line.split_once(": ").expect("one `key: value` per line"))
        .collect();
    assert_eq!(
        fields.keys().copied().collect::<Vec<_>>(),
        ["description", "name"],
        "frontmatter keys"
    );

    let name = fields["name"];
    assert_eq!(name, "neno-config", "the name is the folder's name");
    assert!(name.len() <= 64);
    assert!(
        name.split('-').all(|part| !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())),
        "{name}"
    );

    let description = fields["description"];
    assert!((1..=1024).contains(&description.chars().count()));
    // A plain YAML scalar: these would end it, or make it something else.
    assert!(
        !description.contains(": ") && !description.contains(" #"),
        "{description}"
    );
    assert!(
        !description.starts_with(['"', '\'', '[', '{', '&', '*', '!', '|', '>', '%', '@', '`'])
    );

    assert!(
        body.trim_start().starts_with("# "),
        "the body starts with a heading"
    );
}

/// Every Markdown file of the skill, by its path in the skill's folder.
fn skill_markdown() -> BTreeMap<PathBuf, String> {
    files_under(&skill_in_repository())
        .into_iter()
        .filter(|(path, _)| path.extension().is_some_and(|extension| extension == "md"))
        .map(|(path, bytes)| (path, String::from_utf8(bytes).unwrap()))
        .collect()
}

/// The skill sends agents to `neno config path`, `check` and `schema`
/// instead of guessing, and every `neno …` command its files name exists.
#[test]
fn the_skill_names_only_neno_commands_that_exist() {
    let text = skill_md();
    for command in [
        "neno config path",
        "neno config check",
        "neno config schema",
    ] {
        assert!(text.contains(&format!("`{command}")), "{command}");
    }

    let sandbox = Sandbox::new();
    let mut named = 0;
    let markdown = skill_markdown();
    let spans = markdown.iter().flat_map(|(file, text)| {
        text.split('`')
            .skip(1)
            .step_by(2)
            .map(move |span| (file, span))
    });
    for (file, span) in spans {
        let Some(arguments) = span.strip_prefix("neno ") else {
            continue;
        };
        // The subcommands; options and values follow them.
        let subcommands: Vec<&str> = arguments
            .split_whitespace()
            .take_while(|word| word.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
            .take_while(|word| !word.starts_with('-'))
            .collect();
        let mut args = subcommands.clone();
        args.push("--help");
        let output = run(&mut sandbox.neno(&args));
        assert!(
            output.status.success(),
            "`{span}` in {}: {output:?}",
            file.display()
        );
        named += 1;
    }
    assert!(named >= 3);
}

/// Topics in files of their own (Recipes) are reached through a link in
/// SKILL.md, which must lead to a file of the skill.
#[test]
fn every_file_skill_md_links_to_is_in_the_skill() {
    let files = files_under(&skill_in_repository());
    let text = skill_md();
    let mut linked = Vec::new();
    for link in text.split("](").skip(1) {
        let target = link.split(')').next().unwrap();
        if target.contains("://") || target.starts_with('#') {
            continue;
        }
        assert!(
            files.contains_key(Path::new(target)),
            "SKILL.md links to {target}, which isn't in skills/neno-config/"
        );
        linked.push(target);
    }
    assert!(linked.contains(&"recipes.md"), "{linked:?}");
}

/// The skill is for an agent on the user's desktop, where the config file
/// and the `neno` command are: it says so, and it tells an agent inside a
/// Session (`NENO_SESSION_ID` set) to stop.
#[test]
fn the_skill_says_it_is_for_agents_on_the_users_desktop() {
    let text = skill_md();
    assert!(
        text.contains("this skill is for an agent on the user's desktop computer"),
        "SKILL.md says who it is for"
    );
    assert!(
        text.contains("NENO_SESSION_ID") && text.contains("stop"),
        "SKILL.md tells an agent inside a Session to stop"
    );
}

/// The Recipes topic keeps the three things an agent must tell or know:
/// neno asks the user to approve a Recipe's commands, it runs none after a
/// reboot, and `directory` is where the shell starts.
#[test]
fn the_skills_recipes_text_mentions_approval_reboots_and_directory() {
    let recipes = skill_markdown()
        .remove(Path::new("recipes.md"))
        .expect("the skill has recipes.md");
    for heading in ["## Approval", "## After a reboot"] {
        assert!(recipes.contains(heading), "recipes.md has {heading:?}");
    }
    assert!(
        recipes.contains("asks the user to approve"),
        "recipes.md says neno asks for approval"
    );
    assert!(
        recipes.contains("runs no Recipe commands"),
        "recipes.md says a reboot runs no commands"
    );
    assert!(
        recipes.contains("`directory`") && recipes.contains("directory = "),
        "recipes.md explains and shows `directory`"
    );
    assert!(
        skill_md().contains("recipes.md"),
        "SKILL.md links to recipes.md"
    );
}
