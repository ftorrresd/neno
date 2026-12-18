//! The configuration skill (ADR 0013): a standard agent skill that teaches
//! coding agents to edit neno's config file. Its source is
//! `skills/neno-config/` in the repository; neno embeds every file of it,
//! and `neno skill install` writes them into a skills folder.

use std::io;
use std::path::{Path, PathBuf};

/// The skill's name, and the name of its folder in a skills folder.
pub const NAME: &str = "neno-config";

/// The skill's files, by their path in its folder. Every file in
/// `skills/neno-config/` belongs here; `tests/skill.rs` checks that an
/// installed skill is the repository's folder, file for file.
const FILES: &[(&str, &str)] = &[
    (
        "SKILL.md",
        include_str!("../../../skills/neno-config/SKILL.md"),
    ),
    (
        "recipes.md",
        include_str!("../../../skills/neno-config/recipes.md"),
    ),
    (
        "themes.md",
        include_str!("../../../skills/neno-config/themes.md"),
    ),
];

/// Claude Code's folder for the user's own skills: `~/.claude/skills`.
pub fn claude_code_skills_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    Some(Path::new(&home).join(".claude/skills"))
}

/// Writes the skill into `skills_dir/neno-config/`, replacing the files of
/// a copy that is there already. Returns the skill's folder.
pub fn install(skills_dir: &Path) -> io::Result<PathBuf> {
    let skill_dir = skills_dir.join(NAME);
    for (name, contents) in FILES {
        let path = skill_dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // An agent reading the skill meanwhile sees the old file or the
        // new one, never half of one.
        let temporary = path.with_file_name(format!(".{NAME}.{}.tmp", std::process::id()));
        std::fs::write(&temporary, contents)
            .and_then(|()| std::fs::rename(&temporary, &path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&temporary);
            })?;
    }
    Ok(skill_dir)
}
