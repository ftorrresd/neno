//! The user's own Themes: files in the themes folder, and how they join the
//! bundled ones.

use std::path::{Path, PathBuf};

use neno_theme::{
    Rgb, ThemeCatalogue, ThemeFormat, ThemeOrigin, bundled_themes, read_theme_file,
    read_themes_folder, theme_file_name,
};

fn rgb(hex: &str) -> Rgb {
    Rgb::from_hex(hex).expect("test colour")
}

const TOML_THEME: &str = "background = \"#300000\"\nforeground = \"#ffdddd\"\n";
const GHOSTTY_THEME: &str = "background = #001030\nforeground = #ddeeff\n";

/// A fresh, empty directory for one test.
struct TempDir(PathBuf);

impl TempDir {
    fn new(test: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("neno-theme-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    fn write(&self, name: &str, contents: &str) {
        std::fs::write(self.0.join(name), contents).unwrap();
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_theme_file_is_named_after_its_file() {
    assert_eq!(
        theme_file_name("Prod Red.toml"),
        Some(("Prod Red".to_owned(), ThemeFormat::Toml))
    );
    // Anything else is a Ghostty theme file, named after the whole name.
    assert_eq!(
        theme_file_name("catppuccin-latte.conf"),
        Some(("catppuccin-latte.conf".to_owned(), ThemeFormat::Ghostty))
    );
    assert_eq!(
        theme_file_name("Builtin Dark"),
        Some(("Builtin Dark".to_owned(), ThemeFormat::Ghostty))
    );
    // Hidden files and editor leftovers are not Themes.
    assert_eq!(theme_file_name(".Prod Red.toml.swp"), None);
    assert_eq!(theme_file_name("Prod Red.toml~"), None);
    assert_eq!(theme_file_name("#Prod Red.toml#"), None);

    let toml = read_theme_file("Prod Red.toml", TOML_THEME).unwrap();
    assert_eq!(toml.theme.name(), "Prod Red");
    assert_eq!(toml.theme.background(), rgb("#300000"));

    let ghostty = read_theme_file("Night Owl", GHOSTTY_THEME).unwrap();
    assert_eq!(ghostty.theme.name(), "Night Owl");
    assert_eq!(ghostty.theme.background(), rgb("#001030"));
}

#[test]
fn names_compare_case_insensitively_and_user_themes_replace_bundled_ones() {
    let mut catalogue = ThemeCatalogue::bundled();
    assert_eq!(catalogue.len(), bundled_themes().len());
    assert_eq!(
        catalogue.get("tokyo NIGHT").map(|t| t.name()),
        Some("Tokyo Night")
    );
    assert_eq!(
        catalogue.get("rosé pine moon").map(|t| t.name()),
        Some("Rosé Pine Moon")
    );
    assert!(catalogue.get("No Such Theme").is_none());

    let mine = read_theme_file("tokyo night.toml", TOML_THEME)
        .unwrap()
        .theme;
    catalogue.insert_user_theme(mine);

    // Same number of Themes: the user's replaced the bundled one.
    assert_eq!(catalogue.len(), bundled_themes().len());
    let theme = catalogue.get("Tokyo Night").unwrap();
    assert_eq!(theme.name(), "tokyo night");
    assert_eq!(theme.background(), rgb("#300000"));
    assert_eq!(catalogue.origin("TOKYO NIGHT"), Some(ThemeOrigin::User));
    assert!(matches!(
        catalogue.origin("Catppuccin Mocha"),
        Some(ThemeOrigin::Bundled(source)) if source.family == "Catppuccin"
    ));
}

#[test]
fn the_catalogue_lists_themes_by_name_for_the_picker() {
    let mut catalogue = ThemeCatalogue::bundled();
    catalogue.insert_user_theme(read_theme_file("aaa first.toml", TOML_THEME).unwrap().theme);
    let names: Vec<&str> = catalogue.themes().map(|t| t.name()).collect();

    assert_eq!(names.len(), bundled_themes().len() + 1);
    assert_eq!(names[0], "aaa first");
    let mut sorted = names.clone();
    sorted.sort_by_key(|n| n.to_lowercase());
    assert_eq!(names, sorted);
}

#[test]
fn a_themes_folder_is_read_file_by_file() {
    let dir = TempDir::new("folder");
    dir.write("Prod.toml", TOML_THEME);
    dir.write(
        "Broken.toml",
        "background = \"#000000\"\nforeground = \"red\"\n",
    );
    dir.write(
        "Night Owl",
        "background = #011627\nforeground = #d6deeb\nfont-size = 12\n",
    );
    dir.write(".Prod.toml.swp", "not a theme");
    dir.write("Prod.toml~", "not a theme");
    std::fs::create_dir(dir.path().join("subfolder")).unwrap();

    let folder = read_themes_folder(dir.path()).unwrap();

    let mut names: Vec<&str> = folder.themes.iter().map(|t| t.theme.name()).collect();
    names.sort();
    assert_eq!(names, ["Night Owl", "Prod"]);
    let night_owl = folder
        .themes
        .iter()
        .find(|t| t.theme.name() == "Night Owl")
        .unwrap();
    assert_eq!(night_owl.path, dir.path().join("Night Owl"));
    assert_eq!(night_owl.warnings.len(), 1);
    assert_eq!(night_owl.warnings[0].line, Some(3));

    assert_eq!(folder.failures.len(), 1, "{:?}", folder.failures);
    let failure = &folder.failures[0];
    assert_eq!(failure.path, dir.path().join("Broken.toml"));
    assert_eq!(failure.errors[0].line, Some(2));

    // Together with the bundled Themes.
    let catalogue = ThemeCatalogue::with_user_themes(&folder);
    assert!(catalogue.get("prod").is_some());
    assert!(catalogue.get("night owl").is_some());
    assert!(catalogue.get("broken").is_none());
}

#[test]
fn a_toml_theme_wins_over_a_ghostty_file_with_the_same_name() {
    let dir = TempDir::new("same-name");
    dir.write("Nord", GHOSTTY_THEME);
    dir.write("nord.toml", TOML_THEME);

    let folder = read_themes_folder(dir.path()).unwrap();
    let catalogue = ThemeCatalogue::with_user_themes(&folder);

    assert_eq!(catalogue.get("Nord").unwrap().background(), rgb("#300000"));
    // The file that lost is reported.
    assert_eq!(folder.failures.len(), 1, "{:?}", folder.failures);
    assert_eq!(folder.failures[0].path, dir.path().join("Nord"));
    assert!(folder.failures[0].errors[0].message.contains("nord.toml"));
}

#[test]
fn a_missing_themes_folder_holds_no_themes() {
    let dir = TempDir::new("missing");
    let folder = read_themes_folder(&dir.path().join("themes")).unwrap();
    assert!(folder.themes.is_empty());
    assert!(folder.failures.is_empty());
}

#[test]
fn a_theme_file_larger_than_any_theme_is_a_failure_not_read() {
    let dir = TempDir::new("huge");
    dir.write("Prod.toml", TOML_THEME);
    // Sparse: 4 GiB that take no room.
    std::fs::File::create(dir.path().join("Huge.toml"))
        .unwrap()
        .set_len(4 << 30)
        .unwrap();

    let folder = read_themes_folder(dir.path()).unwrap();

    assert_eq!(folder.themes.len(), 1);
    assert_eq!(folder.failures.len(), 1, "{:?}", folder.failures);
    let failure = &folder.failures[0];
    assert_eq!(failure.path, dir.path().join("Huge.toml"));
    let message = format!("{:?}", failure.errors);
    assert!(message.contains("larger than"), "{message}");
}
