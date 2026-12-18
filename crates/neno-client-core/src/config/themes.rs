//! The themes folder next to the config file (ADR 0015): the user's own
//! Themes, in neno's TOML format or as Ghostty theme files, by name. The
//! files themselves are read and checked by `neno_theme`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use neno_theme::{
    Diagnostic, ThemeCatalogue, ThemeFileFailure, ThemeOrigin, ThemesFolder, read_themes_folder,
    theme_file_name,
};

/// The themes folder for the config file at `config_path`: `themes/` next
/// to it.
pub fn themes_folder(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("themes")
}

/// The names of the Themes the files in `folder` give, whether or not each
/// file is good (an unreadable folder gives none).
pub(super) fn theme_names(folder: &Path) -> BTreeSet<String> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return BTreeSet::new();
    };
    entries
        .filter_map(|entry| {
            let name = entry.ok()?.file_name();
            Some(theme_file_name(name.to_str()?)?.0)
        })
        .collect()
}

/// The Themes in effect: the bundled ones, replaced by the user's from the
/// themes folder. A Theme file that can't be read keeps the Theme it last
/// gave ([`UserThemes::reread`]) and is reported by
/// [`UserThemes::problems`].
#[derive(Clone, Debug, PartialEq)]
pub struct UserThemes {
    folder: PathBuf,
    catalogue: ThemeCatalogue,
    problems: Vec<ThemeFileFailure>,
    warnings: Vec<(PathBuf, Diagnostic)>,
}

impl UserThemes {
    /// The Themes of the themes folder `folder`, read now.
    pub fn read(folder: impl Into<PathBuf>) -> UserThemes {
        UserThemes::read_keeping(folder.into(), None)
    }

    /// The folder read again: a file that can't be read now keeps the
    /// Theme it gave before.
    pub fn reread(&self) -> UserThemes {
        UserThemes::read_keeping(self.folder.clone(), Some(&self.catalogue))
    }

    fn read_keeping(folder: PathBuf, before: Option<&ThemeCatalogue>) -> UserThemes {
        let read = match read_themes_folder(&folder) {
            Ok(read) => read,
            Err(error) => ThemesFolder {
                themes: Vec::new(),
                failures: vec![ThemeFileFailure {
                    path: folder.clone(),
                    errors: vec![Diagnostic {
                        line: None,
                        message: format!("cannot read the themes folder: {error}"),
                    }],
                }],
            },
        };
        let mut catalogue = ThemeCatalogue::with_user_themes(&read);
        if let Some(before) = before {
            for failure in &read.failures {
                let Some((name, _)) = failure
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(theme_file_name)
                else {
                    continue;
                };
                // Another file may give this Theme now.
                if catalogue.origin(&name) == Some(ThemeOrigin::User) {
                    continue;
                }
                if before.origin(&name) == Some(ThemeOrigin::User)
                    && let Some(theme) = before.get(&name)
                {
                    catalogue.insert_user_theme(theme.clone());
                }
            }
        }
        let warnings = read
            .themes
            .iter()
            .flat_map(|file| {
                file.warnings
                    .iter()
                    .map(|warning| (file.path.clone(), warning.clone()))
            })
            .collect();
        UserThemes {
            folder,
            catalogue,
            problems: read.failures,
            warnings,
        }
    }

    /// The themes folder.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Every Theme by name: bundled, user and kept ones.
    pub fn catalogue(&self) -> &ThemeCatalogue {
        &self.catalogue
    }

    /// The names of the Themes the folder's files give, good or not, for
    /// [`super::CheckContext::user_themes`].
    pub fn names(&self) -> BTreeSet<String> {
        theme_names(&self.folder)
    }

    /// The files that give no Theme now, each with its errors.
    pub fn problems(&self) -> &[ThemeFileFailure] {
        &self.problems
    }

    /// The warnings about the good files (a Ghostty file's other keys,
    /// stated chrome colours below 4.5:1 contrast), with each file's path.
    pub fn warnings(&self) -> &[(PathBuf, Diagnostic)] {
        &self.warnings
    }
}
