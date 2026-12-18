//! CI check: every example in the configuration skill passes `neno config
//! check` (ADR 0013), so the skill can't drift from the real format.
//!
//! An example is a fenced code block in any Markdown file of
//! `skills/neno-config/` whose info string names, after the language, the
//! file it is, relative to the config file's folder:
//!
//! ````markdown
//! ```toml config.toml
//! [hosts.dev]
//! ```
//! ````
//!
//! Each example is written alone into a fresh home directory, and passes
//! when `neno config check` prints `no problems found` there: no errors and
//! no warnings. Every `toml` block must name its file, so that none goes
//! unchecked; blocks in other languages are examples only when they name
//! one of [`EXAMPLE_FILES`].
//!
//! New topics in the skill (like [keys] and Recipes) need nothing here: their
//! `config.toml` examples are checked like the Hosts ones. An example names
//! the Hosts it uses in its own `[hosts]` (the home has no ~/.ssh/config).
//!
//! A Theme file is an example named `themes/<file>` (```` ```toml
//! themes/prod-red.toml ```` or ```` ```text themes/Harbour-Night ````; no
//! spaces in the name). It is checked with a config file that uses it
//! (`theme = "<its Theme name>"`), so it must be a good Theme without
//! warnings, under the name neno gives it.

mod common;

use std::path::{Path, PathBuf};

use common::{Sandbox, run, stderr, stdout};

/// The files an example can be, relative to the config file's folder.
const EXAMPLE_FILES: &[&str] = &["config.toml"];

/// The folder whose files are Theme examples, relative to the config
/// file's folder.
const THEMES: &str = "themes/";

/// The file an example in a block with this word after the language is.
fn example_file(word: &str) -> Option<&Path> {
    let theme = word
        .strip_prefix(THEMES)
        .is_some_and(|file| neno_theme::theme_file_name(file).is_some());
    (theme || EXAMPLE_FILES.contains(&word)).then(|| Path::new(word))
}

/// A fenced code block: where it starts, its info string and its text.
struct CodeBlock {
    line: usize,
    info: String,
    text: String,
}

/// The fenced code blocks (``` or ~~~, indented or not) of `markdown`.
fn code_blocks(markdown: &str) -> Vec<CodeBlock> {
    let mut blocks = Vec::new();
    let mut lines = markdown.lines().enumerate();
    while let Some((index, line)) = lines.next() {
        let indent = line.len() - line.trim_start().len();
        let opener = line.trim_start();
        let Some(fence_char) = ['`', '~'].into_iter().find(|c| opener.starts_with(*c)) else {
            continue;
        };
        let fence_len = opener.chars().take_while(|c| *c == fence_char).count();
        if fence_len < 3 {
            continue;
        }
        let mut block = CodeBlock {
            line: index + 1,
            info: opener[fence_len..].trim().to_owned(),
            text: String::new(),
        };
        for (_, line) in lines.by_ref() {
            let trimmed = line.trim();
            if trimmed.len() >= fence_len && trimmed.chars().all(|c| c == fence_char) {
                break;
            }
            let strip = line.len() - line.trim_start().len();
            block.text.push_str(&line[strip.min(indent)..]);
            block.text.push('\n');
        }
        blocks.push(block);
    }
    blocks
}

/// One example: which Markdown file and line it is at, and the file it is.
struct Example {
    place: String,
    file: PathBuf,
    text: String,
}

/// The examples of one Markdown file, and the problems with blocks that
/// look like examples but can't be checked.
fn examples(name: &str, markdown: &str) -> (Vec<Example>, Vec<String>) {
    let mut examples = Vec::new();
    let mut problems = Vec::new();
    for block in code_blocks(markdown) {
        let place = format!("{name}:{}", block.line);
        let mut words = block.info.split_whitespace();
        let language = words.next().unwrap_or_default();
        let word = words.next();
        match word.and_then(example_file) {
            Some(file) => examples.push(Example {
                place,
                file: file.to_owned(),
                text: block.text,
            }),
            None if language == "toml" => problems.push(format!(
                "{place}: a TOML block must name the file it is, after the language \
                 (one of {EXAMPLE_FILES:?}, or {THEMES}<file>), like ```toml config.toml; \
                 found ```{}",
                block.info
            )),
            None => {}
        }
    }
    (examples, problems)
}

/// Runs `neno config check` on an example, alone in a fresh home.
fn check(example: &Example) -> Result<(), String> {
    let sandbox = Sandbox::new();
    sandbox.write_in_config_dir(&example.file, &example.text);
    if let Some(file) = example.file.to_str().and_then(|f| f.strip_prefix(THEMES)) {
        let (name, _) = neno_theme::theme_file_name(file).expect("a Theme file name");
        sandbox.write_config(&format!("theme = {name:?}\n"));
    }
    let output = run(&mut sandbox.neno(&["config", "check"]));
    let clean = format!(
        "{}: no problems found\n",
        sandbox.config_dir().join("config.toml").display()
    );
    if output.status.success() && stdout(&output) == clean {
        Ok(())
    } else {
        Err(format!(
            "{}: this {} example fails `neno config check`:\n{}{}{}",
            example.place,
            example.file.display(),
            example.text,
            stdout(&output),
            stderr(&output),
        ))
    }
}

/// Checks every example in the Markdown files given by name and text.
/// Returns the examples' texts, and every failure.
fn check_skill(markdown_files: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    let mut checked = Vec::new();
    let mut failures = Vec::new();
    for (name, markdown) in markdown_files {
        let (examples, problems) = examples(name, markdown);
        failures.extend(problems);
        failures.extend(examples.iter().filter_map(|example| check(example).err()));
        checked.extend(examples.into_iter().map(|example| example.text));
    }
    (checked, failures)
}

/// Every Markdown file under `skills/neno-config/`, by its path there.
fn skill_markdown_files() -> Vec<(String, String)> {
    fn walk(root: &Path, dir: &Path, files: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, files);
            } else if path.extension().is_some_and(|extension| extension == "md") {
                let name = path.strip_prefix(root).unwrap().display().to_string();
                files.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/neno-config");
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    files.sort();
    files
}

#[test]
fn every_example_in_the_skill_passes_neno_config_check() {
    let files = skill_markdown_files();
    assert!(files.iter().any(|(name, _)| name == "SKILL.md"));

    let (checked, failures) = check_skill(&files);

    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    assert!(
        checked.len() >= 5,
        "only {} examples found in the skill",
        checked.len()
    );
    let recipes = checked
        .iter()
        .filter(|text| text.contains("[recipes."))
        .count();
    assert!(recipes >= 2, "only {recipes} Recipe examples in the skill");
    let keys = checked
        .iter()
        .filter(|text| text.contains("[keys]"))
        .count();
    assert!(keys >= 3, "only {keys} key binding examples in the skill");
    let themes = checked
        .iter()
        .filter(|text| text.starts_with("theme = "))
        .count();
    assert!(themes >= 2, "only {themes} Theme examples in the skill");
    let theme_files = checked
        .iter()
        .filter(|text| text.contains("background = "))
        .count();
    assert!(
        theme_files >= 3,
        "only {theme_files} Theme file examples in the skill"
    );
    let host_themes = checked
        .iter()
        .filter(|text| {
            text.lines()
                .skip_while(|line| !line.starts_with("[hosts."))
                .any(|line| line.starts_with("theme = "))
        })
        .count();
    assert!(
        host_themes >= 2,
        "only {host_themes} per-Host Theme examples in the skill"
    );
}

/// The check itself: it must catch a broken example and a TOML block that
/// doesn't say which file it is, wherever they sit.
#[test]
fn the_example_check_reports_broken_and_unnamed_examples() {
    let markdown = "\
# A skill

```toml config.toml
[hosts.dev]
```

1. A list item:

   ```toml config.toml
   [hosts.web]
   port = 0
   ```

~~~toml
[hosts.db]
~~~

```toml theme.toml
[palette]
```

```sh
neno config check
```

````toml config.toml
[hosts.mail]
address = \"mail.example.com\"
user = \"\"
````

```toml themes/prod-red.toml
background = \"#300000\"
foreground = \"#ffffff\"
```

```text themes/Broken
background = #300000
foreground = white
```
";
    let files = [("guide.md".to_owned(), markdown.to_owned())];

    let (checked, failures) = check_skill(&files);

    assert_eq!(checked.len(), 5, "{failures:#?}");
    assert_eq!(failures.len(), 5, "{failures:#?}");
    assert!(failures[0].starts_with("guide.md:14: a TOML block must name"));
    assert!(failures[1].starts_with("guide.md:18: a TOML block must name"));
    assert!(failures[2].starts_with("guide.md:9: this config.toml example fails"));
    assert!(failures[2].contains(":2:8: error: hosts.web.port"));
    assert!(failures[3].starts_with("guide.md:26: this config.toml example fails"));
    assert!(failures[3].contains("hosts.mail.user"));
    assert!(failures[4].starts_with("guide.md:37: this themes/Broken example fails"));
    assert!(failures[4].contains("Broken:2: error: "), "{}", failures[4]);
}
