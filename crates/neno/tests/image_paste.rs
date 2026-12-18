//! Pasting a screenshot as a Drop (ticket 34; Seam 2, no display):
//! Ctrl+Shift+V with only an image on the clipboard copies it into the
//! Session's Drops folder on the Host as a PNG file and types its path, by
//! the rules of ticket 33 (a space, never Enter; nothing replaced). Text
//! on the clipboard is pasted as before, and Ctrl+V is only a key.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::keys::{ctrl, ctrl_shift, release};
use common::window::Window;
use neno_platform::{Clipboard, ClipboardImageError, Event};
use neno_render::ui::BannerKind;

/// A tiny PNG file's bytes: the signature, then an IHDR chunk (the
/// window never decodes it).
fn png(tag: u8) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    bytes.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, tag]);
    bytes
}

fn press_and_release(window: &mut Window, key: neno_vt::KeyEvent) {
    window.event(Event::Key(key.clone()));
    window.event(Event::Key(release(&key)));
}

fn paste(window: &mut Window) {
    press_and_release(window, ctrl_shift('v'));
}

/// The only Session's ID.
fn session_id(window: &Window) -> String {
    let sessions = window.host.sessions();
    sessions[0]["session_id"].as_str().unwrap().to_owned()
}

/// Session `id`'s Drops folder on the Host.
fn drops_dir(window: &Window, id: &str) -> PathBuf {
    let machines = window.host.cache_home.join("neno/machines");
    let machine = fs::read_dir(&machines)
        .expect("the machine's cache directory")
        .next()
        .unwrap()
        .unwrap()
        .path();
    machine.join("drops").join(id)
}

/// The files that arrived in `dir` (not partial files of Transfers still
/// copying), sorted; none if it isn't there.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().path())
                .filter(|path| !path.file_name().unwrap().to_string_lossy().starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// Starts reading what the Session gets, without line editing or echo, up
/// to the first space; `got=` and the bytes come out when it arrives.
fn read_to_space(window: &mut Window) {
    window.type_text(
        "stty -icanon -echo; echo RE\"\"ADY; read -r -d ' ' x; stty sane; \
         printf 'got=%q\\n' \"$x\"\r",
    );
    window.wait_for_text("\nREADY");
}

/// Waits for `text` on screen, lines joined: long paths wrap.
fn wait_for(window: &mut Window, text: &str) {
    window.wait_until(&format!("{text:?}"), |w| {
        w.shown().replace('\n', "").contains(text)
    });
}

fn banners(window: &Window) -> Vec<(BannerKind, String)> {
    window
        .connection()
        .ui()
        .banners()
        .iter()
        .map(|banner| (banner.kind, banner.text.clone()))
        .collect()
}

#[test]
fn ctrl_shift_v_with_only_an_image_drops_a_png_and_types_its_path() {
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);
    window.surface.image = Some(Ok(png(1)));

    read_to_space(&mut window);
    paste(&mut window);

    let drops = drops_dir(&window, &id);
    window.wait_until("the image in the Drops folder", |_| {
        !files_in(&drops).is_empty()
    });
    let files = files_in(&drops);
    assert_eq!(files.len(), 1, "{files:?}");
    let remote = &files[0];
    let name = remote.file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with("screenshot-") && name.ends_with(".png"),
        "{name}"
    );
    wait_for(&mut window, &format!("got={}", remote.display()));
    assert_eq!(fs::read(remote).unwrap(), png(1));
    assert_eq!(
        fs::metadata(remote).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // The path is followed by a space, never Enter: the shell is back at
    // its prompt only because `read` stopped at the space.
    window.wait_for_prompt();
}

#[test]
fn a_pasted_image_never_replaces_one_pasted_before() {
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);
    let drops = drops_dir(&window, &id);

    window.surface.image = Some(Ok(png(1)));
    read_to_space(&mut window);
    paste(&mut window);
    wait_for(&mut window, "got=");
    window.wait_for_prompt();
    window.surface.image = Some(Ok(png(2)));
    read_to_space(&mut window);
    paste(&mut window);
    window.wait_until("two images in the Drops folder", |_| {
        files_in(&drops).len() == 2
    });

    let mut contents: Vec<_> = files_in(&drops)
        .iter()
        .map(|file| fs::read(file).unwrap())
        .collect();
    contents.sort();
    assert_eq!(contents, vec![png(1), png(2)]);
}

#[test]
fn text_on_the_clipboard_is_pasted_as_before_even_beside_an_image() {
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);
    window
        .surface
        .clipboards
        .insert(Clipboard::Standard, "echo pasted-$((40+2))".to_owned());
    window.surface.image = Some(Ok(png(1)));

    paste(&mut window);
    window.type_text("\r");
    window.wait_for_text("\npasted-42");

    window.pump_for(Duration::from_millis(300));
    assert!(files_in(&drops_dir(&window, &id)).is_empty());
}

#[test]
fn ctrl_v_is_a_key_for_the_program_and_reads_no_clipboard() {
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);
    window.surface.image = Some(Ok(png(1)));

    read_to_space(&mut window);
    // vim's visual-block mode, bash's quoted insert: the program gets ^V.
    press_and_release(&mut window, ctrl('v'));
    window.type_text(" ");

    wait_for(&mut window, "got=$'\\026'");
    assert_eq!(window.surface.reads_asked, 0);
    window.pump_for(Duration::from_millis(300));
    assert!(files_in(&drops_dir(&window, &id)).is_empty());
}

#[test]
fn an_image_that_isnt_taken_is_explained_and_nothing_is_typed() {
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);

    for (refused, why) in [
        (ClipboardImageError::TooLarge, "larger than 64 MiB"),
        (ClipboardImageError::NotPng, "isn't a PNG image"),
    ] {
        window.surface.image = Some(Err(refused));
        paste(&mut window);
        let shown = banners(&window);
        assert!(
            shown
                .iter()
                .any(|(kind, text)| *kind == BannerKind::Warning && text.contains(why)),
            "{shown:?}"
        );
    }

    window.run("echo still-$((1+1))", "still-2");
    window.pump_for(Duration::from_millis(300));
    assert!(files_in(&drops_dir(&window, &id)).is_empty());
}
