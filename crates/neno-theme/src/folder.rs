//! The themes folder next to the config file, and the Themes available by
//! name: the bundled ones, replaced by the user's with the same name.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::catalogue::{ThemeSource, bundled_themes};
use crate::diagnostic::{Diagnostic, LoadedTheme, ThemeFileError};
use crate::files::read_ghostty_theme;
use crate::theme::Theme;
use crate::toml_theme::read_toml_theme;

/// The two Theme file formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeFormat {
    /// neno's TOML format: a file ending in `.toml`.
    Toml,
    /// A Ghostty theme file: any other file.
    Ghostty,
}

/// The Theme name and format for a file in the themes folder: a `.toml`
/// file is a neno Theme named after the file without the extension, and any
/// other file is a Ghostty theme file named after the whole file name.
/// `None` for files that are not Themes: hidden files (`.name`) and editor
/// leftovers (`name~`, `#name#`).
pub fn theme_file_name(file_name: &str) -> Option<(String, ThemeFormat)> {
    if file_name.is_empty()
        || file_name.starts_with('.')
        || file_name.starts_with('#')
        || file_name.ends_with('~')
    {
        return None;
    }
    let stem = file_name.len().checked_sub(".toml".len()).and_then(|at| {
        let (stem, extension) = file_name.split_at_checked(at)?;
        extension.eq_ignore_ascii_case(".toml").then_some(stem)
    });
    match stem {
        Some(stem) if !stem.is_empty() => Some((stem.to_owned(), ThemeFormat::Toml)),
        Some(_) => None,
        None => Some((file_name.to_owned(), ThemeFormat::Ghostty)),
    }
}

/// Reads one file of the themes folder, by its file name and contents.
pub fn read_theme_file(file_name: &str, contents: &str) -> Result<LoadedTheme, ThemeFileError> {
    match theme_file_name(file_name) {
        Some((name, ThemeFormat::Toml)) => read_toml_theme(&name, contents),
        Some((name, ThemeFormat::Ghostty)) => read_ghostty_theme(&name, contents),
        None => Err(ThemeFileError {
            errors: vec![Diagnostic {
                line: None,
                message: format!("`{file_name}` is not a Theme file name"),
            }],
        }),
    }
}

/// A Theme read from the themes folder.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeFile {
    pub path: PathBuf,
    pub format: ThemeFormat,
    pub theme: Theme,
    pub warnings: Vec<Diagnostic>,
}

/// A file in the themes folder that gives no Theme.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeFileFailure {
    pub path: PathBuf,
    pub errors: Vec<Diagnostic>,
}

/// Everything in the themes folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemesFolder {
    /// One per Theme name.
    pub themes: Vec<ThemeFile>,
    /// Files that could not be read, and files whose Theme name another
    /// file already gives.
    pub failures: Vec<ThemeFileFailure>,
}

/// Reads every Theme file directly in `dir`. A folder that doesn't exist
/// holds no Themes. Two files naming the same Theme (names compare
/// case-insensitively): a TOML Theme wins over a Ghostty file, otherwise
/// the file name that sorts last; the other is reported as a failure.
pub fn read_themes_folder(dir: &Path) -> std::io::Result<ThemesFolder> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ThemesFolder::default()),
        Err(e) => return Err(e),
    };
    let mut paths: Vec<PathBuf> = entries
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    paths.sort();

    let mut folder = ThemesFolder::default();
    for path in paths {
        let failure = |message: String| ThemeFileFailure {
            path: path.clone(),
            errors: vec![Diagnostic {
                line: None,
                message,
            }],
        };
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            folder
                .failures
                .push(failure("the file name is not UTF-8".to_owned()));
            continue;
        };
        let Some((_, format)) = theme_file_name(file_name) else {
            continue;
        };
        // Subfolders are not Themes; a link to a file is.
        if !path.metadata().is_ok_and(|m| m.is_file()) {
            if path.is_symlink() {
                folder
                    .failures
                    .push(failure("the link leads nowhere".to_owned()));
            }
            continue;
        }
        let contents = match read_capped(&path) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(_) => {
                    folder
                        .failures
                        .push(failure("the file is not UTF-8 text".to_owned()));
                    continue;
                }
            },
            Err(e) => {
                folder.failures.push(failure(e.to_string()));
                continue;
            }
        };
        match read_theme_file(file_name, &contents) {
            Ok(loaded) => folder.themes.push(ThemeFile {
                path,
                format,
                theme: loaded.theme,
                warnings: loaded.warnings,
            }),
            Err(error) => folder.failures.push(ThemeFileFailure {
                path,
                errors: error.errors,
            }),
        }
    }
    folder.keep_one_per_name();
    Ok(folder)
}

impl ThemesFolder {
    fn keep_one_per_name(&mut self) {
        let mut winners: HashMap<String, usize> = HashMap::new();
        for (index, file) in self.themes.iter().enumerate() {
            let key = file.theme.name().to_lowercase();
            let wins = match winners.get(&key) {
                None => true,
                Some(&other) => {
                    let rank = |f: &ThemeFile| (f.format == ThemeFormat::Toml, f.path.clone());
                    rank(file) > rank(&self.themes[other])
                }
            };
            if wins {
                winners.insert(key, index);
            }
        }
        let themes = std::mem::take(&mut self.themes);
        for (index, file) in themes.iter().enumerate() {
            let winner = winners[&file.theme.name().to_lowercase()];
            if winner == index {
                continue;
            }
            let used = themes[winner].path.file_name().unwrap_or_default();
            self.failures.push(ThemeFileFailure {
                path: file.path.clone(),
                errors: vec![Diagnostic {
                    line: None,
                    message: format!(
                        "`{}` names the same Theme as `{}`, which is used instead",
                        file.path.file_name().unwrap_or_default().to_string_lossy(),
                        used.to_string_lossy()
                    ),
                }],
            });
        }
        self.themes = themes
            .into_iter()
            .enumerate()
            .filter(|(index, file)| winners[&file.theme.name().to_lowercase()] == *index)
            .map(|(_, file)| file)
            .collect();
        self.failures.sort_by(|a, b| a.path.cmp(&b.path));
    }
}

/// Where a Theme in a [`ThemeCatalogue`] comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeOrigin {
    Bundled(&'static ThemeSource),
    User,
}

/// The Themes available by name. Names compare case-insensitively, and a
/// user Theme replaces a bundled Theme with the same name.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeCatalogue {
    /// Sorted by lower-case name.
    entries: Vec<(String, Theme, ThemeOrigin)>,
}

impl ThemeCatalogue {
    /// The bundled Themes alone.
    pub fn bundled() -> ThemeCatalogue {
        let mut catalogue = ThemeCatalogue {
            entries: Vec::new(),
        };
        for bundled in bundled_themes() {
            catalogue.insert(
                bundled.theme().clone(),
                ThemeOrigin::Bundled(bundled.source()),
            );
        }
        catalogue
    }

    /// The bundled Themes and the Themes of a themes folder.
    pub fn with_user_themes(folder: &ThemesFolder) -> ThemeCatalogue {
        let mut catalogue = ThemeCatalogue::bundled();
        for file in &folder.themes {
            catalogue.insert_user_theme(file.theme.clone());
        }
        catalogue
    }

    /// Adds a user Theme, replacing any Theme with the same name.
    pub fn insert_user_theme(&mut self, theme: Theme) {
        self.insert(theme, ThemeOrigin::User);
    }

    fn insert(&mut self, theme: Theme, origin: ThemeOrigin) {
        let key = theme.name().to_lowercase();
        match self.entries.binary_search_by(|(k, _, _)| k.cmp(&key)) {
            Ok(at) => self.entries[at] = (key, theme, origin),
            Err(at) => self.entries.insert(at, (key, theme, origin)),
        }
    }

    fn find(&self, name: &str) -> Option<&(String, Theme, ThemeOrigin)> {
        let key = name.to_lowercase();
        self.entries
            .binary_search_by(|(k, _, _)| k.as_str().cmp(&key))
            .ok()
            .map(|at| &self.entries[at])
    }

    /// The Theme with this name, compared case-insensitively.
    pub fn get(&self, name: &str) -> Option<&Theme> {
        self.find(name).map(|(_, theme, _)| theme)
    }

    pub fn origin(&self, name: &str) -> Option<ThemeOrigin> {
        self.find(name).map(|(_, _, origin)| *origin)
    }

    /// Every Theme, sorted by name case-insensitively.
    pub fn themes(&self) -> impl Iterator<Item = &Theme> {
        self.entries.iter().map(|(_, theme, _)| theme)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The largest Theme file read: a Theme is a few KiB of text.
const MAX_THEME_FILE_LEN: u64 = 1024 * 1024;

/// Reads a Theme file of at most [`MAX_THEME_FILE_LEN`] bytes.
fn read_capped(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_THEME_FILE_LEN + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_THEME_FILE_LEN {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("the file is larger than {} KiB", MAX_THEME_FILE_LEN / 1024),
        ));
    }
    Ok(bytes)
}
