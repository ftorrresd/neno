//! The manual release checklist (`docs/release-checklist.md`, ticket 42)
//! and each release's results (`docs/releases/<release-id>.md`).
//!
//! - `cargo xtask checklist new ID` writes an empty results file: a row per
//!   checklist item (`### K1. Keys` headings), a column per desktop.
//! - `cargo xtask checklist check [FILE...]` checks results files (default:
//!   every one in `docs/releases/`): every item of the checklist has a row,
//!   no row names an item the checklist lacks, every cell says `pass`,
//!   `fail` or `n/a`, every `fail` and `n/a` has a note, and who tested
//!   when is filled in.

use std::path::{Path, PathBuf};

use crate::workspace_root;

/// The checklist, relative to the workspace.
pub const CHECKLIST: &str = "docs/release-checklist.md";
/// Where results files live, relative to the workspace.
pub const RESULTS_DIR: &str = "docs/releases";
/// The desktops every item is checked on, as the results' columns.
pub const DESKTOPS: &[&str] = &["GNOME Wayland", "GNOME X11", "KDE"];
/// What a cell may say.
const RESULTS: &[&str] = &["pass", "fail", "n/a"];
/// The fields above the table that must be filled in.
const FIELDS: &[&str] = &["Tested by", "Date", "Machines"];

/// A checklist item: `K1` and its title.
#[derive(Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub title: String,
}

/// The items of a checklist: its `### ID. Title` headings, where ID is a
/// capital letter and a number.
pub fn items(checklist: &str) -> Vec<Item> {
    checklist
        .lines()
        .filter_map(|line| line.strip_prefix("### "))
        .filter_map(|heading| {
            let (id, title) = heading.split_once(". ")?;
            is_item_id(id).then(|| Item {
                id: id.to_owned(),
                title: title.trim().to_owned(),
            })
        })
        .collect()
}

fn is_item_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && !chars.as_str().is_empty()
        && chars.all(|c| c.is_ascii_digit())
}

/// An empty results file for `release_id`.
pub fn results_template(release_id: &str, items: &[Item]) -> String {
    let mut out = format!(
        "# Release checklist results: {release_id}\n\n\
         The manual checks of `docs/release-checklist.md` for Release `{release_id}`.\n\
         Each cell: `pass`, `fail` or `n/a`; say what happened in the notes of every\n\
         `fail` and `n/a` (and link the issue filed for a `fail`).\n\n"
    );
    for field in FIELDS {
        out += &format!("- {field}: \n");
    }
    out += "\n| Item |";
    for desktop in DESKTOPS {
        out += &format!(" {desktop} |");
    }
    out += " Notes |\n|---|";
    for _ in DESKTOPS {
        out += "---|";
    }
    out += "---|\n";
    for item in items {
        out += &format!("| {}. {} |", item.id, item.title);
        for _ in DESKTOPS {
            out += " |";
        }
        out += " |\n";
    }
    out
}

/// What is wrong with a results file, given the checklist's items.
pub fn results_problems(results: &str, items: &[Item]) -> Vec<String> {
    let mut problems = Vec::new();
    for field in FIELDS {
        let filled = results.lines().any(|line| {
            line.strip_prefix("- ")
                .and_then(|l| l.strip_prefix(field))
                .and_then(|l| l.strip_prefix(':'))
                .is_some_and(|value| !value.trim().is_empty())
        });
        if !filled {
            problems.push(format!("\"{field}\" isn't filled in"));
        }
    }
    let mut seen = Vec::new();
    for line in results.lines() {
        let Some(row) = line
            .trim()
            .strip_prefix('|')
            .and_then(|l| l.strip_suffix('|'))
        else {
            continue;
        };
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let Some((id, _)) = cells[0].split_once(". ") else {
            continue;
        };
        if !is_item_id(id) {
            continue;
        }
        if !items.iter().any(|item| item.id == id) {
            problems.push(format!("{id} isn't an item of the checklist"));
            continue;
        }
        if seen.contains(&id) {
            problems.push(format!("{id} has more than one row"));
            continue;
        }
        seen.push(id);
        if cells.len() != DESKTOPS.len() + 2 {
            problems.push(format!(
                "{id}: {} cells, not {} (item, {}, notes)",
                cells.len(),
                DESKTOPS.len() + 2,
                DESKTOPS.join(", ")
            ));
            continue;
        }
        let note = cells[DESKTOPS.len() + 1];
        for (desktop, cell) in DESKTOPS.iter().zip(&cells[1..]) {
            let cell = cell.to_ascii_lowercase();
            if cell.is_empty() {
                problems.push(format!("{id} on {desktop}: no result yet"));
            } else if !RESULTS.contains(&cell.as_str()) {
                problems.push(format!(
                    "{id} on {desktop}: {cell:?} isn't one of {}",
                    RESULTS.join(", ")
                ));
            } else if cell != "pass" && note.is_empty() {
                problems.push(format!("{id} on {desktop} is {cell} without a note"));
            }
        }
    }
    for item in items {
        if !seen.contains(&item.id.as_str()) {
            problems.push(format!("{}. {} has no row", item.id, item.title));
        }
    }
    problems
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn checklist_items() -> Result<Vec<Item>, String> {
    let items = items(&read(&workspace_root().join(CHECKLIST))?);
    if items.is_empty() {
        return Err(format!("{CHECKLIST} has no items (`### K1. Title`)"));
    }
    Ok(items)
}

/// The results files in `docs/releases/` (every `.md` but `README.md`).
pub fn results_files() -> Result<Vec<PathBuf>, String> {
    let dir = workspace_root().join(RESULTS_DIR);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "md"))
        .filter(|path| path.file_name().is_some_and(|n| n != "README.md"))
        .collect();
    files.sort();
    Ok(files)
}

/// `cargo xtask checklist new ID | check [FILE...]`.
pub fn checklist(args: &[&str]) -> Result<(), String> {
    match args {
        ["new", release_id] => {
            if !crate::package::is_release_id(release_id) {
                return Err(format!("{release_id:?} isn't a release ID"));
            }
            let path = workspace_root()
                .join(RESULTS_DIR)
                .join(format!("{release_id}.md"));
            if path.exists() {
                return Err(format!("{} exists already", path.display()));
            }
            let text = results_template(release_id, &checklist_items()?);
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            println!("{}", path.display());
            Ok(())
        }
        ["check", files @ ..] => {
            let items = checklist_items()?;
            let files: Vec<PathBuf> = if files.is_empty() {
                results_files()?
            } else {
                files.iter().map(PathBuf::from).collect()
            };
            let mut problems = Vec::new();
            for file in &files {
                for problem in results_problems(&read(file)?, &items) {
                    problems.push(format!("{}: {problem}", file.display()));
                }
            }
            if problems.is_empty() {
                println!("{} results file(s) complete", files.len());
                Ok(())
            } else {
                Err(problems.join("\n"))
            }
        }
        _ => Err("usage: cargo xtask checklist new RELEASE_ID | check [FILE...]".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str =
        "# Checklist\n\n### S1. Doctor\n\ntext\n\n### K1. Keys\n\n### Not an item\n";

    fn filled(template: &str) -> String {
        template
            .replace("- Tested by: ", "- Tested by: someone")
            .replace("- Date: ", "- Date: 2026-12-18")
            .replace("- Machines: ", "- Machines: AlmaLinux 9.5 VMs")
    }

    #[test]
    fn items_are_the_numbered_headings() {
        assert_eq!(
            items(SAMPLE),
            [
                Item {
                    id: "S1".to_owned(),
                    title: "Doctor".to_owned()
                },
                Item {
                    id: "K1".to_owned(),
                    title: "Keys".to_owned()
                }
            ]
        );
    }

    #[test]
    fn a_new_results_file_has_every_item_and_nothing_recorded() {
        let items = items(SAMPLE);
        let template = results_template("1.0.0", &items);
        let problems = results_problems(&template, &items);
        assert!(problems.contains(&"\"Tested by\" isn't filled in".to_owned()));
        assert!(problems.contains(&"S1 on GNOME Wayland: no result yet".to_owned()));
        assert!(problems.contains(&"K1 on KDE: no result yet".to_owned()));
        assert!(!problems.iter().any(|p| p.contains("has no row")));
    }

    #[test]
    fn a_complete_results_file_passes() {
        let items = items(SAMPLE);
        let text = filled(&results_template("1.0.0", &items))
            .replace(
                "| S1. Doctor | | | | |",
                "| S1. Doctor | pass | pass | pass | |",
            )
            .replace(
                "| K1. Keys | | | | |",
                "| K1. Keys | pass | Fail | n/a | #12; no KDE VM |",
            );
        assert_eq!(results_problems(&text, &items), Vec::<String>::new());
    }

    #[test]
    fn failures_need_notes_and_results_must_be_known() {
        let items = items(SAMPLE);
        let text = filled(&results_template("1.0.0", &items))
            .replace(
                "| S1. Doctor | | | | |",
                "| S1. Doctor | ok | fail | pass | |",
            )
            .replace(
                "| K1. Keys | | | | |",
                "| K9. Gone | pass | pass | pass | |",
            );
        assert_eq!(
            results_problems(&text, &items),
            [
                "S1 on GNOME Wayland: \"ok\" isn't one of pass, fail, n/a",
                "S1 on GNOME X11 is fail without a note",
                "K9 isn't an item of the checklist",
                "K1. Keys has no row",
            ]
        );
    }

    /// The real checklist has items with unique IDs, and every recorded
    /// release covers them.
    #[test]
    fn the_checklist_and_every_recorded_release() {
        let items = checklist_items().unwrap();
        let mut ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        ids.sort();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count, "item IDs repeat in {CHECKLIST}");
        for file in results_files().unwrap() {
            let problems = results_problems(&read(&file).unwrap(), &items);
            assert!(problems.is_empty(), "{}: {problems:#?}", file.display());
        }
    }
}
