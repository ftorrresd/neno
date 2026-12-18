//! Transfers in the window (ticket 35), on a headless window (Seam 2: what
//! the window shows and does, from its events) against a Host on this
//! computer: Shift+drop into the shell's directory, `neno get` into the
//! Downloads folder, Upload… and Download… in the palette, the progress
//! toasts with Cancel and Retry, and the overwrite question.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::keys::{ctrl_shift, press};
use common::window::{TITLE_BAR, Window};
use neno_platform::Event;
use neno_render::ui::{NoticeHit, PointerButton, PointerEvent};
use neno_vt::{Key, Mods};

/// A window at its shell's prompt, in `dir` under the Host's home
/// directory (made if needed), once the shell has reported it.
fn window_in(dir: &str) -> Window {
    let mut window = Window::open(900, 600);
    window.wait_for_prompt();
    if !dir.is_empty() {
        std::fs::create_dir_all(window.host.home.join(dir)).unwrap();
        window.run(&format!("cd {dir} && echo now-in-$((40+2))"), "now-in-42");
        window.wait_for_prompt();
    }
    // The shell's report of its directory comes apart from its output.
    let cwd = window.host.home.canonicalize().unwrap().join(dir);
    window.wait_until("the shell's directory", |w| {
        w.connection().shell_directory() == Some(cwd.as_path())
    });
    window
}

/// The toasts' texts, oldest first.
fn toasts(window: &Window) -> Vec<String> {
    window
        .connection()
        .ui()
        .toasts()
        .iter()
        .map(|toast| toast.text.clone())
        .collect()
}

fn wait_for_toast(window: &mut Window, text: &str) {
    window.wait_until(&format!("a toast saying {text:?}"), |w| {
        toasts(w).iter().any(|toast| toast.contains(text))
    });
}

fn wait_for_file(window: &mut Window, path: &Path, contents: &[u8]) {
    window.wait_until(&format!("{}", path.display()), |_| {
        std::fs::read(path).is_ok_and(|bytes| bytes == contents)
    });
}

/// The files in `dir`, sorted.
fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn local_file(dir: &tempfile::TempDir, name: &str, contents: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, contents).unwrap();
    path
}

/// The middle of the terminal area.
fn over_terminal() -> (f64, f64) {
    (300.0, f64::from(TITLE_BAR) + 200.0)
}

fn pointer(window: &mut Window, event: PointerEvent) {
    window.event(Event::Pointer {
        event,
        mods: Mods::empty(),
        scroll: None,
    });
}

/// Clicks the button `action` of the toast whose text contains `text`.
fn click_toast_button(window: &mut Window, text: &str, action: &'static str) {
    let id = window
        .connection()
        .ui()
        .toasts()
        .iter()
        .find(|toast| toast.text.contains(text))
        .unwrap_or_else(|| panic!("no toast saying {text:?}: {:?}", toasts(window)))
        .id;
    let layout = window.connection_mut().layout();
    let toast = layout
        .toasts
        .iter()
        .find(|toast| toast.id == id)
        .expect("the toast is visible");
    let rect = toast.rect();
    let mut at = None;
    'find: for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            let point = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            if toast.hit(point.0, point.1) == Some(NoticeHit::Action(action)) {
                at = Some(point);
                break 'find;
            }
        }
    }
    let (x, y) = at.unwrap_or_else(|| panic!("the toast has no {action:?} button"));
    pointer(window, PointerEvent::Moved { x, y });
    pointer(
        window,
        PointerEvent::Pressed {
            x,
            y,
            button: PointerButton::Left,
            time: Duration::from_secs(1),
        },
    );
    pointer(
        window,
        PointerEvent::Released {
            x,
            y,
            button: PointerButton::Left,
        },
    );
}

/// The open dialog's title.
fn dialog_title(window: &Window) -> Option<String> {
    window
        .connection()
        .ui()
        .dialog()
        .map(|dialog| dialog.title().to_owned())
}

/// Presses the open dialog's button labelled `label`.
fn press_dialog_button(window: &mut Window, label: &str) {
    let layout = window.connection_mut().layout();
    let dialog = window.connection().ui().dialog().expect("a dialog");
    let index = dialog
        .buttons()
        .iter()
        .position(|button| button.label == label)
        .unwrap_or_else(|| panic!("no {label:?} button"));
    let rect = layout
        .overlay
        .as_ref()
        .and_then(|overlay| overlay.dialog())
        .and_then(|dialog| dialog.button(index))
        .expect("the button's place");
    let (x, y) = (
        f64::from(rect.x + rect.width / 2),
        f64::from(rect.y + rect.height / 2),
    );
    pointer(window, PointerEvent::Moved { x, y });
    pointer(
        window,
        PointerEvent::Pressed {
            x,
            y,
            button: PointerButton::Left,
            time: Duration::from_secs(2),
        },
    );
    pointer(
        window,
        PointerEvent::Released {
            x,
            y,
            button: PointerButton::Left,
        },
    );
}

/// The open value step's prompt and text.
fn step(window: &Window) -> Option<(String, String)> {
    let picker = window.connection().ui().picker()?;
    Some((
        picker.prompt().unwrap_or_default().to_owned(),
        picker.query().to_owned(),
    ))
}

/// Runs a palette command by typing its title.
fn palette_command(window: &mut Window, title: &str) {
    window.key(ctrl_shift('p'));
    window.type_text(title);
    window.key(press(Key::Enter, "", None));
}

fn enter(window: &mut Window) {
    window.key(press(Key::Enter, "", None));
}

fn backspaces(window: &mut Window, n: usize) {
    for _ in 0..n {
        window.key(press(Key::Backspace, "", None));
    }
}

#[test]
fn shift_drop_copies_files_into_the_shells_directory() {
    let mut window = window_in("project");
    let local = tempfile::tempdir().unwrap();
    let a = local_file(&local, "notes.md", b"notes");
    let b = local_file(&local, "data with space.csv", b"1,2,3");

    let (x, y) = over_terminal();
    window.shift_drop(x, y, vec![a, b]);

    let project = window.host.home.join("project");
    wait_for_file(&mut window, &project.join("notes.md"), b"notes");
    wait_for_file(&mut window, &project.join("data with space.csv"), b"1,2,3");
    wait_for_toast(&mut window, "Uploaded notes.md to");
    // Nothing was typed into the Session: it is a Transfer, not a Drop.
    let last = window.shown();
    assert_eq!(
        last.lines().rev().find(|line| !line.is_empty()),
        Some("$"),
        "{last}"
    );
}

#[test]
fn shift_drop_without_a_known_directory_copies_nothing() {
    let mut window = Window::open(900, 600);
    let local = tempfile::tempdir().unwrap();
    let a = local_file(&local, "notes.md", b"notes");
    // Before the Session is attached.
    let (x, y) = over_terminal();
    window.shift_drop(x, y, vec![a]);
    let banners: Vec<_> = window
        .connection()
        .ui()
        .banners()
        .iter()
        .map(|banner| banner.text.clone())
        .collect();
    assert!(
        banners
            .iter()
            .any(|text| text.starts_with("Nothing was copied")),
        "{banners:?}"
    );
}

#[test]
fn neno_get_downloads_into_the_downloads_folder() {
    let mut window = window_in("out");
    std::fs::write(window.host.home.join("out/report.txt"), "results").unwrap();

    window.run("neno get report.txt", "report.txt: downloading to desk");

    let downloaded = window.downloads.path().join("report.txt");
    wait_for_file(&mut window, &downloaded, b"results");
    wait_for_toast(&mut window, "Downloaded report.txt to");
}

#[test]
fn download_asks_for_a_path_on_the_host_in_a_value_step() {
    let mut window = window_in("logs");
    std::fs::write(window.host.home.join("logs/build.log"), "ok").unwrap();

    palette_command(&mut window, "Download");
    let home = window.host.home.canonicalize().unwrap();
    assert_eq!(
        step(&window),
        Some((
            "Remote path".to_owned(),
            format!("{}/", home.join("logs").display())
        ))
    );
    window.type_text("build.log");
    enter(&mut window);
    assert_eq!(step(&window), None, "the box closed");

    let downloaded = window.downloads.path().join("build.log");
    wait_for_file(&mut window, &downloaded, b"ok");
}

#[test]
fn upload_asks_where_on_the_host_then_which_file() {
    let mut window = window_in("site");
    let local = tempfile::tempdir().unwrap();
    let file = local_file(&local, "index.html", b"<p>hi</p>");

    palette_command(&mut window, "Upload");
    let site = window.host.home.canonicalize().unwrap().join("site");
    assert_eq!(
        step(&window),
        Some(("Remote path".to_owned(), format!("{}/", site.display())))
    );
    window.type_text("public");
    std::fs::create_dir(site.join("public")).unwrap();
    enter(&mut window);
    assert_eq!(
        step(&window),
        Some((
            "File to upload (on this computer)".to_owned(),
            "~/".to_owned()
        ))
    );
    // A file that isn't there keeps the step open.
    backspaces(&mut window, 2);
    window.type_text("/no/such/file");
    enter(&mut window);
    let (prompt, _) = step(&window).expect("the step stays open");
    assert!(prompt.contains("isn't a file"), "{prompt}");
    backspaces(&mut window, "/no/such/file".len());
    window.type_text(&file.display().to_string());
    enter(&mut window);
    assert_eq!(step(&window), None, "the box closed");

    wait_for_file(&mut window, &site.join("public/index.html"), b"<p>hi</p>");
}

#[test]
fn an_existing_file_is_never_overwritten_without_asking() {
    let mut window = window_in("");
    let home = window.host.home.clone();
    std::fs::write(home.join("a.txt"), "new").unwrap();
    let downloads = window.downloads.path().to_owned();
    std::fs::write(downloads.join("a.txt"), "old").unwrap();

    // Keep both: the new one gets a free name.
    window.run("neno get a.txt", "downloading to");
    window.wait_until("the question", |w| dialog_title(w).is_some());
    assert_eq!(dialog_title(&window).as_deref(), Some("Replace a.txt?"));
    press_dialog_button(&mut window, "Keep both");
    wait_for_file(&mut window, &downloads.join("a-1.txt"), b"new");
    assert_eq!(std::fs::read(downloads.join("a.txt")).unwrap(), b"old");

    // Don't copy: nothing changes.
    window.run("clear; neno get a.txt", "downloading to");
    window.wait_until("the question", |w| dialog_title(w).is_some());
    press_dialog_button(&mut window, "Don't copy");
    window.pump_for(Duration::from_millis(500));
    assert_eq!(files_in(&downloads), ["a-1.txt", "a.txt"]);
    assert_eq!(std::fs::read(downloads.join("a.txt")).unwrap(), b"old");

    // Replace.
    window.run("clear; neno get a.txt", "downloading to");
    window.wait_until("the question", |w| dialog_title(w).is_some());
    press_dialog_button(&mut window, "Replace");
    wait_for_file(&mut window, &downloads.join("a.txt"), b"new");
    assert_eq!(files_in(&downloads), ["a-1.txt", "a.txt"]);
}

/// Makes a file of `size` bytes on the Host that is slow enough to copy
/// to watch (not sparse, so not all zeros).
fn big_file(path: &Path, size: usize) -> Vec<u8> {
    let contents: Vec<u8> = (0..size).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(path, &contents).unwrap();
    contents
}

#[test]
fn the_progress_view_shows_each_transfer_and_can_cancel_it() {
    let mut window = window_in("");
    let home = window.host.home.clone();
    big_file(&home.join("big.bin"), 400 * 1024 * 1024);
    std::fs::write(home.join("small.txt"), "s").unwrap();

    window.run("neno get big.bin small.txt", "downloading to");
    wait_for_toast(&mut window, "Downloading big.bin");
    // The second one waits its turn, shown too.
    assert!(
        toasts(&window)
            .iter()
            .any(|toast| toast == "Waiting to download small.txt"),
        "{:?}",
        toasts(&window)
    );
    let progress = window
        .connection()
        .ui()
        .toasts()
        .iter()
        .find(|toast| toast.text.contains("big.bin"))
        .and_then(|toast| toast.progress);
    assert!(progress.is_some(), "a progress bar");

    click_toast_button(&mut window, "big.bin", "cancel");
    window.wait_until("big.bin's toast to go", |w| {
        !toasts(w).iter().any(|toast| toast.contains("big.bin"))
    });
    // The next one ran; nothing is left of the cancelled one.
    let downloads = window.downloads.path().to_owned();
    wait_for_file(&mut window, &downloads.join("small.txt"), b"s");
    assert_eq!(files_in(&downloads), ["small.txt"]);
}

/// The Host's transfer processes (their `HOME` is the sandbox's).
fn transfer_pids(home: &Path) -> Vec<u32> {
    let wanted = format!("HOME={}", home.display());
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
            cmdline.split(|b| *b == 0).any(|arg| arg == b"transfer")
                && environ
                    .split(|b| *b == 0)
                    .any(|var| var == wanted.as_bytes())
        })
        .collect()
}

#[test]
fn an_interrupted_transfer_resumes_where_it_stopped() {
    let mut window = window_in("");
    let home = window.host.home.clone();
    let contents = big_file(&home.join("big.bin"), 200 * 1024 * 1024);

    window.run("neno get big.bin", "downloading to");
    wait_for_toast(&mut window, "Downloading big.bin");
    window.wait_until("some of it to arrive", |w| {
        toasts(w)
            .iter()
            .any(|toast| toast.contains("big.bin") && !toast.contains("— 0 B of"))
    });
    // The link to the Host drops: its transfer channel goes.
    for pid in transfer_pids(&home) {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status();
    }
    wait_for_toast(&mut window, "big.bin: interrupted");

    click_toast_button(&mut window, "big.bin: interrupted", "retry");
    let downloaded = window.downloads.path().join("big.bin");
    window.wait_until("the whole file", |_| {
        std::fs::metadata(&downloaded).is_ok_and(|meta| meta.len() == contents.len() as u64)
    });
    assert!(std::fs::read(&downloaded).unwrap() == contents);
    wait_for_toast(&mut window, "Downloaded big.bin");
}

#[test]
fn an_interrupted_transfer_resumes_by_itself_once_reconnected() {
    let policy = neno_client_core::connection::ReconnectPolicy {
        first_delay: Duration::from_secs(1),
        max_delay: Duration::from_secs(1),
        heartbeat_interval: Duration::from_millis(500),
        heartbeat_timeout: Duration::from_secs(2),
    };
    let mut window = Window::open_with(
        neno_client_core::config::Host::alias("lab"),
        900,
        600,
        |core| core.with_reconnect_policy(policy),
    );
    window.wait_for_prompt();
    let home = window.host.home.clone();
    let contents = big_file(&home.join("big.bin"), 200 * 1024 * 1024);

    window.run("neno get big.bin", "downloading to");
    window.wait_until("some of it to arrive", |w| {
        toasts(w)
            .iter()
            .any(|toast| toast.contains("Downloading big.bin") && !toast.contains("— 0 B of"))
    });
    // The link drops: the bridges and the transfer channel go.
    let marker = home.to_string_lossy().into_owned();
    for pid in std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
    {
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
        let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        if (cmdline.contains(" bridge") || cmdline.contains(" transfer"))
            && String::from_utf8_lossy(&environ).contains(&marker)
        {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
    }

    // No Retry pressed: reconnecting resumes it.
    let downloaded = window.downloads.path().join("big.bin");
    window.wait_until("the whole file", |_| {
        std::fs::metadata(&downloaded).is_ok_and(|meta| meta.len() == contents.len() as u64)
    });
    assert!(std::fs::read(&downloaded).unwrap() == contents);
}
