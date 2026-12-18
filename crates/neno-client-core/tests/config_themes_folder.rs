//! The themes folder next to the config file: user Themes, in neno's TOML
//! format or as Ghostty theme files, reloaded when they are saved. A
//! broken Theme file keeps that Theme's last good colours and is reported.

use std::path::PathBuf;

use neno_client_core::config::{LiveConfig, Reload, themes_folder};
use neno_theme::{Rgb, ThemeOrigin};

struct Dir {
    dir: tempfile::TempDir,
}

impl Dir {
    fn new() -> Dir {
        let dir = Dir {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir_all(dir.themes()).unwrap();
        dir
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("neno/config.toml")
    }

    fn themes(&self) -> PathBuf {
        self.dir.path().join("neno/themes")
    }

    fn write_config(&self, text: &str) {
        std::fs::write(self.config_path(), text).unwrap();
    }

    fn write_theme(&self, file: &str, text: &str) {
        std::fs::write(self.themes().join(file), text).unwrap();
    }

    fn live(&self) -> LiveConfig {
        LiveConfig::load_with_ssh_config(self.config_path(), None)
    }
}

fn background(live: &LiveConfig, name: &str) -> Rgb {
    live.themes()
        .get(name)
        .unwrap_or_else(|| panic!("no Theme {name:?}"))
        .background()
}

const RED: &str = "background = \"#300000\"\nforeground = \"#ffffff\"\n";

#[test]
fn the_themes_folder_is_next_to_the_config_file() {
    let dir = Dir::new();
    assert_eq!(themes_folder(&dir.config_path()), dir.themes());
}

#[test]
fn toml_files_and_ghostty_files_are_themes() {
    let dir = Dir::new();
    dir.write_theme("Prod Red.toml", RED);
    dir.write_theme("Night Owl", "background = 011627\nforeground = d6deeb\n");

    let live = dir.live();

    assert_eq!(background(&live, "prod red"), Rgb::new(0x30, 0, 0));
    assert_eq!(background(&live, "Night Owl"), Rgb::new(0x01, 0x16, 0x27));
    assert_eq!(live.themes().origin("Night Owl"), Some(ThemeOrigin::User));
    assert!(live.theme_problems().is_empty());
}

#[test]
fn a_user_theme_replaces_the_bundled_theme_of_the_same_name() {
    let dir = Dir::new();
    dir.write_theme("dracula.toml", RED);

    let live = dir.live();

    assert_eq!(background(&live, "Dracula"), Rgb::new(0x30, 0, 0));
    assert_eq!(live.themes().origin("Dracula"), Some(ThemeOrigin::User));
}

#[test]
fn a_config_file_naming_a_user_theme_is_good() {
    let dir = Dir::new();
    dir.write_theme("Prod Red.toml", RED);
    dir.write_config("theme = \"Prod Red\"\n");

    let live = dir.live();

    assert!(live.problem().is_none(), "{:?}", live.problem());
    assert_eq!(live.config().theme_name(), "Prod Red");
}

#[test]
fn a_saved_theme_file_is_reloaded() {
    let dir = Dir::new();
    dir.write_theme("Prod Red.toml", RED);
    let mut live = dir.live();
    assert_eq!(live.reload(), Reload::Unchanged);

    dir.write_theme(
        "Prod Red.toml",
        "background = \"#400000\"\nforeground = \"#ffffff\"\n",
    );
    assert_eq!(live.reload(), Reload::Applied);
    assert_eq!(background(&live, "Prod Red"), Rgb::new(0x40, 0, 0));

    std::fs::remove_file(dir.themes().join("Prod Red.toml")).unwrap();
    assert_eq!(live.reload(), Reload::Applied);
    assert!(live.themes().get("Prod Red").is_none());
}

#[test]
fn a_theme_added_later_is_drawn_by_the_config_file_naming_it() {
    let dir = Dir::new();
    dir.write_config("theme = \"Prod Red\"\n");
    let mut live = dir.live();
    assert!(live.problem().is_none());
    assert_eq!(live.warnings().len(), 1, "no such Theme yet");
    assert_eq!(live.config().theme_name(), "Tokyo Night");

    dir.write_theme("Prod Red.toml", RED);
    assert_eq!(live.reload(), Reload::Applied);
    assert!(live.problem().is_none());
    assert!(live.warnings().is_empty());
    assert_eq!(live.config().theme_name(), "Prod Red");
}

#[test]
fn a_broken_theme_file_keeps_its_last_good_theme_and_is_reported() {
    let dir = Dir::new();
    dir.write_theme("Prod Red.toml", RED);
    dir.write_config("theme = \"Prod Red\"\n");
    let mut live = dir.live();

    dir.write_theme(
        "Prod Red.toml",
        "background = \"#400000\"\nforeground = \"white\"\n",
    );
    assert_eq!(live.reload(), Reload::Applied);
    assert_eq!(
        background(&live, "Prod Red"),
        Rgb::new(0x30, 0, 0),
        "the last good colours stay"
    );
    assert!(live.problem().is_none(), "the config file is fine");
    let problems = live.theme_problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].path, dir.themes().join("Prod Red.toml"));
    assert_eq!(problems[0].errors[0].line, Some(2));

    dir.write_theme(
        "Prod Red.toml",
        "background = \"#400000\"\nforeground = \"#ffffff\"\n",
    );
    assert_eq!(live.reload(), Reload::Applied);
    assert_eq!(background(&live, "Prod Red"), Rgb::new(0x40, 0, 0));
    assert!(live.theme_problems().is_empty());
}

#[test]
fn a_broken_theme_file_at_startup_leaves_the_bundled_theme() {
    let dir = Dir::new();
    dir.write_theme("Dracula.toml", "background = \"#300000\"\n");

    let live = dir.live();

    assert_eq!(
        live.themes()
            .origin("Dracula")
            .map(|o| o == ThemeOrigin::User),
        Some(false)
    );
    assert_eq!(live.theme_problems().len(), 1);
}

#[test]
fn ghostty_warnings_are_kept() {
    let dir = Dir::new();
    dir.write_theme(
        "Night Owl",
        "background = 011627\nforeground = d6deeb\nfont-size = 14\n",
    );

    let live = dir.live();

    let warnings = live.theme_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].0, dir.themes().join("Night Owl"));
    assert_eq!(warnings[0].1.line, Some(3));
}

#[test]
fn a_host_can_have_a_user_theme_of_its_own() {
    let dir = Dir::new();
    dir.write_theme("Prod Red.toml", RED);
    dir.write_config("[hosts.prod]\naddress = \"10.0.0.9\"\ntheme = \"prod red\"\n");

    let live = dir.live();

    assert!(live.problem().is_none(), "{:?}", live.problem());
    let name = live.config().theme_name_for("prod");
    assert_eq!(background(&live, name), Rgb::new(0x30, 0, 0));
}
