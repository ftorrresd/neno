//! The Theme picker (themes ticket 06), on a headless window (Seam 2: what
//! the window draws from its keys, the config file on disk, and what the
//! Session's worker was told), against a Host on this computer.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::keys::{ctrl_shift, press};
use common::window::Window;
use neno::app::AppConfig;
use neno_client_core::config::LiveConfig;
use neno_render::Frame;
use neno_vt::{Key, KeyEvent, Mods};

fn escape() -> KeyEvent {
    press(Key::Escape, "\x1b", None)
}

fn enter() -> KeyEvent {
    press(Key::Enter, "\r", None)
}

fn down() -> KeyEvent {
    let mut key = press(Key::ArrowDown, "", None);
    key.mods = Mods::empty();
    key
}

/// A bundled Theme.
fn theme(name: &str) -> &'static neno_theme::Theme {
    neno_theme::bundled_theme(name).unwrap_or_else(|| panic!("{name} is bundled"))
}

/// A colour as the frame holds it: `0x00RRGGBB`.
fn packed(colour: neno_theme::Rgb) -> u32 {
    u32::from(colour.r) << 16 | u32::from(colour.g) << 8 | u32::from(colour.b)
}

/// A config file saying `text`, with `themes` (file name, contents) in the
/// themes folder next to it.
struct ConfigFile {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl ConfigFile {
    fn new(text: &str, themes: &[(&str, &str)]) -> ConfigFile {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neno/config.toml");
        std::fs::create_dir_all(path.with_file_name("themes")).unwrap();
        for (file, contents) in themes {
            std::fs::write(path.with_file_name("themes").join(file), contents).unwrap();
        }
        std::fs::write(&path, text).unwrap();
        ConfigFile { _dir: dir, path }
    }

    /// The file as the app reads it.
    fn load(&self) -> AppConfig {
        AppConfig::new(LiveConfig::load_with_ssh_config(&self.path, None))
    }

    fn text(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap()
    }
}

/// A window on its Host's prompt, configured from `config`.
fn window(config: &ConfigFile) -> Window {
    let mut window = Window::open(640, 400);
    window.configure(&config.load());
    window.wait_for_prompt();
    // Something in colour, to see the Theme's palette too.
    window.run(
        "printf '\\033[31mred\\033[0m %s\\n' plain-$((6*7))",
        "plain-42",
    );
    window.pump(Duration::from_millis(200));
    window
}

/// Opens the palette and chooses "Theme…".
fn open_picker(window: &mut Window) {
    window.key(ctrl_shift('p'));
    window.type_text("theme");
    window.key(enter());
    assert_eq!(prompt(window).as_deref(), Some("Theme"));
}

/// The box's prompt line, while it asks for a value.
fn prompt(window: &Window) -> Option<String> {
    let picker = window.connection().ui().picker()?;
    picker.prompt().map(str::to_owned)
}

/// The box's rows, as `title (detail)`.
fn rows(window: &Window) -> Vec<String> {
    let picker = window.connection().ui().picker().expect("the box");
    let rows = picker.items().iter().map(|item| match &item.detail {
        Some(detail) => format!("{} ({detail})", item.title),
        None => item.title.clone(),
    });
    rows.collect()
}

fn highlighted(window: &Window) -> String {
    let picker = window.connection().ui().picker().expect("the box");
    picker.items()[picker.selected().expect("a row is highlighted")]
        .title
        .clone()
}

fn is_open(window: &Window) -> bool {
    window.connection().ui().picker().is_some()
}

/// The terminal's top-left pixel (padding: its background), below the
/// title bar.
fn corner(window: &mut Window) -> u32 {
    let area = window.connection_mut().layout().terminal;
    window.surface.screen[(area.y * window.surface.size.0 + area.x) as usize]
}

/// The title bar's top-left pixel.
fn title_bar(window: &Window) -> u32 {
    window.surface.screen[0]
}

/// The background colour the Session's worker answers programs with, as
/// its metadata file keeps it (`#rrggbb`).
fn worker_background(window: &Window) -> Option<String> {
    let root = window.host.home.parent().unwrap();
    let record = find(root, "session.json")?;
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(record).ok()?).ok()?;
    json["presentation"]["background"]
        .as_str()
        .map(str::to_owned)
}

fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
        if entry.file_type().ok()?.is_dir()
            && let Some(found) = find(&path, name)
        {
            return Some(found);
        }
    }
    None
}

fn hex(colour: neno_theme::Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", colour.r, colour.g, colour.b)
}

#[test]
fn theme_lists_every_theme_with_fuzzy_matching_the_kept_one_highlighted() {
    let mine = "background = \"#101010\"\nforeground = \"#e0e0e0\"\n";
    let config = ConfigFile::new("theme = \"Dracula\"\n", &[("Midnight Oil.toml", mine)]);
    let mut window = window(&config);

    open_picker(&mut window);
    let rows = rows(&window);
    // The bundled Themes, and the themes folder's.
    assert_eq!(
        rows.len(),
        neno_theme::bundled_themes().len() + 1,
        "{rows:?}"
    );
    assert!(
        rows.contains(&"Midnight Oil (dark, yours)".to_owned()),
        "{rows:?}"
    );
    assert!(
        rows.contains(&"Catppuccin Latte (light)".to_owned()),
        "{rows:?}"
    );
    assert_eq!(highlighted(&window), "Dracula");

    window.type_text("ctplat");
    assert_eq!(highlighted(&window), "Catppuccin Latte");
    // Accents need not be typed.
    for _ in 0.."ctplat".len() {
        window.key(press(Key::Backspace, "", None));
    }
    window.type_text("frappe");
    assert_eq!(highlighted(&window), "Catppuccin Frappé");
    window.key(escape());
    window.key(escape());
    assert!(!is_open(&window));
}

#[test]
fn moving_through_the_list_previews_each_theme_in_the_window_only_and_esc_restores_it() {
    let config = ConfigFile::new("", &[]);
    let mut window = window(&config);
    let tokyo = theme("Tokyo Night");
    window.wait_until("the worker has the kept Theme", |w| {
        worker_background(w) == Some(hex(tokyo.background()))
    });
    let before = window.surface.screen.clone();
    assert_eq!(corner(&mut window), packed(tokyo.background()));

    open_picker(&mut window);
    window.type_text("latte");
    let latte = theme("Catppuccin Latte");
    assert_eq!(highlighted(&window), "Catppuccin Latte");
    // The whole window: the terminal and the chrome.
    assert_eq!(corner(&mut window), packed(latte.background()));
    assert_eq!(title_bar(&window), packed(latte.chrome().title_bar));
    let latte_red = window
        .surface
        .screen
        .iter()
        .filter(|&&p| p == packed(latte.palette()[1]))
        .count();
    assert!(latte_red > 0, "the red text is in Latte's red");

    // Every move, through typing or the arrow keys.
    window.key(escape());
    assert_eq!(prompt(&window).as_deref(), None, "back at the results");
    window.key(enter());
    window.type_text("tokyo");
    window.key(down());
    let previewed = highlighted(&window);
    assert_ne!(previewed, "Tokyo Night", "{:?}", rows(&window));
    let shown = neno_theme::bundled_theme(&previewed).unwrap();
    assert_eq!(corner(&mut window), packed(shown.background()));

    // The worker heard of none of them.
    window.pump(Duration::from_millis(300));
    assert_eq!(worker_background(&window), Some(hex(tokyo.background())));

    // Esc goes back to the results, Esc again closes the box: the frame
    // is the one from before, to the pixel.
    window.key(escape());
    window.key(escape());
    assert!(!is_open(&window));
    window.draw();
    assert!(window.surface.screen == before, "the frame is restored");
    assert_eq!(worker_background(&window), Some(hex(tokyo.background())));
    assert_eq!(config.text(), "", "nothing written");
}

#[test]
fn keeping_a_theme_for_all_hosts_writes_the_top_level_setting_keeping_comments() {
    let text = "# My neno settings\ntheme = \"Nord\" # cool and calm\n\n[hosts.lab] # the lab\nuser = \"me\"\n";
    let config = ConfigFile::new(text, &[]);
    let mut window = window(&config);

    open_picker(&mut window);
    window.type_text("gruvbox light hard");
    let chosen = highlighted(&window);
    window.key(enter());
    // The second question.
    assert_eq!(prompt(&window), Some(format!("Keep {chosen} for")));
    assert_eq!(rows(&window), ["This Host (lab)", "All Hosts"]);
    assert_eq!(highlighted(&window), "All Hosts");
    // Esc there goes back to the list, the Theme still highlighted.
    window.key(escape());
    assert_eq!(prompt(&window).as_deref(), Some("Theme"));
    assert_eq!(highlighted(&window), chosen);
    window.key(enter());
    window.key(enter());
    assert!(!is_open(&window));

    assert_eq!(
        config.text(),
        format!(
            "# My neno settings\ntheme = \"{chosen}\" # cool and calm\n\n[hosts.lab] # the lab\nuser = \"me\"\n"
        )
    );
    // Kept: the window shows it, and the worker answers with it.
    let kept = neno_theme::bundled_theme(&chosen).unwrap();
    assert_eq!(corner(&mut window), packed(kept.background()));
    window.wait_until("the worker has the kept Theme", |w| {
        worker_background(w) == Some(hex(kept.background()))
    });
    // The reload the write starts changes nothing more.
    window.configure(&config.load());
    assert_eq!(corner(&mut window), packed(kept.background()));
}

#[test]
fn keeping_a_theme_for_this_host_writes_it_in_the_hosts_entry() {
    let text = "theme = \"Nord\"\n\n# The lab machine\n[hosts.lab]\nuser = \"me\" # not root\n";
    let config = ConfigFile::new(text, &[]);
    let mut window = window(&config);

    open_picker(&mut window);
    window.type_text("rose pine dawn");
    assert_eq!(highlighted(&window), "Rosé Pine Dawn");
    window.key(enter());
    window.key(press(Key::ArrowUp, "", None));
    assert_eq!(highlighted(&window), "This Host");
    window.key(enter());
    assert!(!is_open(&window));
    assert_eq!(
        config.text(),
        "theme = \"Nord\"\n\n# The lab machine\n[hosts.lab]\nuser = \"me\" # not root\ntheme = \"Rosé Pine Dawn\"\n"
    );
    let dawn = theme("Rosé Pine Dawn");
    window.configure(&config.load());
    assert_eq!(corner(&mut window), packed(dawn.background()));

    // Its own Theme from now on: the next pick asks "this Host" first,
    // and all Hosts leaves this window in its own Theme.
    open_picker(&mut window);
    window.type_text("dracula");
    window.key(enter());
    assert_eq!(highlighted(&window), "This Host");
    assert_eq!(
        rows(&window),
        [
            "This Host (lab)",
            "All Hosts (lab keeps its own Theme, Rosé Pine Dawn)"
        ]
    );
    window.key(down());
    window.key(enter());
    assert!(config.text().starts_with("theme = \"Dracula\"\n"));
    assert_eq!(corner(&mut window), packed(dawn.background()));
}

#[test]
fn an_alias_only_host_gets_an_entry_with_just_its_theme() {
    let config = ConfigFile::new("theme = \"Nord\" # the default\n", &[]);
    let mut window = window(&config);
    open_picker(&mut window);
    window.type_text("kanagawa lotus");
    window.key(enter());
    window.key(press(Key::ArrowUp, "", None));
    window.key(enter());
    assert_eq!(
        config.text(),
        "theme = \"Nord\" # the default\n\n[hosts.lab]\ntheme = \"Kanagawa Lotus\"\n"
    );
}

#[test]
fn a_config_file_neno_cannot_edit_keeps_the_question_open_saying_why() {
    let config = ConfigFile::new("", &[]);
    let mut window = window(&config);
    open_picker(&mut window);
    window.type_text("nord");
    window.key(enter());
    // Broken in an editor meanwhile: neno doesn't write over it.
    std::fs::write(&config.path, "theme = \n").unwrap();
    window.key(enter());
    let prompt = prompt(&window).expect("the question stays open");
    assert!(prompt.starts_with("Keep Nord for — "), "{prompt}");
    assert_eq!(config.text(), "theme = \n");
    // Back to the list, to the results, closed: the kept Theme is back.
    window.key(escape());
    window.key(escape());
    window.key(escape());
    assert!(!is_open(&window));
    assert_eq!(
        corner(&mut window),
        packed(theme("Tokyo Night").background())
    );
}

#[test]
fn the_theme_picker_golden() {
    let config = ConfigFile::new("", &[]);
    let mut window = Window::open(720, 420);
    window.configure(&config.load());
    window.wait_for_prompt();
    open_picker(&mut window);
    window.type_text("catppuccin");
    window.key(down());
    let (width, height) = window.surface.size;
    let frame = Frame::from_pixels(width, height, window.surface.screen.clone());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    if let Err(error) = neno_render::golden::check(&dir, "theme_picker_preview", &frame) {
        panic!("{error}");
    }
}
