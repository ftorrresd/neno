//! Drops by drag and drop (Seam 2, no display): files dragged
//! onto a Tab are copied into its Session's Drops folder on the Host, and
//! their paths are typed into that Session, never with Enter, and only
//! while that is safe; otherwise the window shows the path.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::keys::{press, typing};
use common::window::{TIMEOUT, Window};
use neno_client_core::bridge::{AttachOptions, Bridge, BridgeOptions, ClientIdentity};
use neno_platform::{Clipboard, Event};
use neno_render::ui::{BannerKind, NoticeHit, TitleBarHit};
use neno_vt::{Key, Mods};

/// A folder standing for the Client's computer, with files to drop.
fn desktop() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("neno-desk")
        .tempdir_in("/tmp")
        .unwrap()
}

/// Drops `paths` on the window at `(x, y)`.
fn drop_at(window: &mut Window, (x, y): (f64, f64), paths: &[PathBuf]) {
    window.event(Event::FilesDropped {
        x,
        y,
        paths: paths.to_vec(),
        mods: Mods::empty(),
    });
}

/// Files over this size are asked about first (`LARGE_DROP`).
const LARGE: u64 = 100 * 1024 * 1024;

/// Somewhere over the terminal.
const TERMINAL: (f64, f64) = (200.0, 200.0);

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

/// Starts reading what the Session gets, without line editing or echo,
/// up to the first space; `got=` and the bytes come out when it arrives.
fn read_to_space(window: &mut Window, bracketed: bool) {
    let on = if bracketed {
        "printf '\\e[?2004h'; "
    } else {
        ""
    };
    window.type_text(&format!(
        "{on}stty -icanon -echo; echo RE\"\"ADY; read -r -d ' ' x; stty sane; \
         printf '\\e[?2004lgot=%q\\n' \"$x\"\r"
    ));
    window.wait_for_text("\nREADY");
}

/// Waits for `text` on screen, lines joined: long paths wrap.
fn wait_for(window: &mut Window, text: &str) {
    window.wait_until(&format!("{text:?}"), |w| unwrapped(w).contains(text));
}

/// What the window shows, with wrapped lines joined.
fn unwrapped(window: &Window) -> String {
    window.shown().replace('\n', "")
}

fn banners(window: &Window) -> Vec<(BannerKind, String)> {
    window
        .host_window()
        .ui()
        .banners()
        .iter()
        .map(|banner| (banner.kind, banner.text.clone()))
        .collect()
}

fn key(window: &mut Window, key: Key, mods: Mods) {
    let mut event = press(key, "", None);
    event.mods = mods;
    window.event(Event::Key(event));
}

#[test]
fn a_dropped_file_reaches_the_host_and_its_path_is_typed_with_a_space() {
    let desk = desktop();
    let shot = desk.path().join("shot.png");
    fs::write(&shot, b"png bytes").unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);

    read_to_space(&mut window, false);
    drop_at(&mut window, TERMINAL, std::slice::from_ref(&shot));

    let remote = drops_dir(&window, &id).join("shot.png");
    wait_for(&mut window, &format!("got={}", remote.display()));
    assert_eq!(fs::read(&remote).unwrap(), b"png bytes");
    assert_eq!(
        fs::metadata(&remote).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn the_path_is_a_bracketed_paste_when_the_program_asks_for_one() {
    let desk = desktop();
    let shot = desk.path().join("shot.png");
    fs::write(&shot, b"png").unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);

    read_to_space(&mut window, true);
    drop_at(&mut window, TERMINAL, &[shot]);

    let remote = drops_dir(&window, &id).join("shot.png");
    wait_for(
        &mut window,
        &format!("got=$'\\E[200~{}\\E[201~'", remote.display()),
    );
}

#[test]
fn a_path_that_needs_it_is_quoted_and_nothing_runs() {
    let desk = desktop();
    let shot = desk.path().join("my shot.png");
    fs::write(&shot, b"png").unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);

    // At the prompt: readline shows the path on the command line, and no
    // Enter follows, so the line stays there unrun.
    drop_at(&mut window, TERMINAL, &[shot]);
    let remote = drops_dir(&window, &id).join("my shot.png");
    let line = format!("$ '{}'", remote.display());
    wait_for(&mut window, &line);
    window.pump_for(Duration::from_millis(500));
    let shown = unwrapped(&window);
    assert!(shown.trim_end().ends_with(&line), "{shown}");
    assert_eq!(shown.matches("$ ").count(), 1, "nothing ran: {shown}");
}

#[test]
fn several_files_each_succeed_or_fail_on_their_own() {
    let desk = desktop();
    let one = desk.path().join("one.txt");
    let locked = desk.path().join("locked.txt");
    let two = desk.path().join("two.txt");
    fs::write(&one, b"1").unwrap();
    fs::write(&locked, b"secret").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    fs::write(&two, b"2").unwrap();
    let missing = desk.path().join("missing.txt");
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);
    let drops = drops_dir(&window, &id);

    // Read both paths: up to the second space.
    window.type_text(
        "stty -icanon -echo; echo RE\"\"ADY; read -r -d ' ' a; read -r -d ' ' b; stty sane; \
         printf 'got=%s+%s\\n' \"$a\" \"$b\"\r",
    );
    window.wait_for_text("\nREADY");
    drop_at(&mut window, TERMINAL, &[one, missing, locked, two]);

    wait_for(
        &mut window,
        &format!(
            "got={}+{}",
            drops.join("one.txt").display(),
            drops.join("two.txt").display()
        ),
    );
    window.wait_until("both failures", |w| banners(w).len() == 2);
    let banners = banners(&window);
    assert!(
        banners.iter().all(|(kind, _)| *kind == BannerKind::Warning),
        "{banners:?}"
    );
    assert!(banners[0].1.contains("missing.txt"), "{banners:?}");
    assert!(
        banners.iter().any(|(_, text)| text.contains("locked.txt")),
        "{banners:?}"
    );
    assert!(!drops.join("locked.txt").exists());
}

#[test]
fn a_drop_lands_in_the_tab_it_was_dropped_on_even_after_switching() {
    let desk = desktop();
    let shot = desk.path().join("shot.png");
    fs::write(&shot, vec![7u8; 4 * 1024 * 1024]).unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let first = session_id(&window);
    read_to_space(&mut window, false);

    // A second Tab, shown.
    let mut new_tab = typing("T").remove(0);
    new_tab.mods = Mods::CTRL | Mods::SHIFT;
    window.event(Event::Key(new_tab));
    window.wait_until("a second Session", |w| w.host.sessions().len() == 2);
    window.wait_for_prompt();
    let tabs: Vec<u64> = window
        .host_window()
        .ui()
        .title_bar()
        .tabs()
        .iter()
        .map(|tab| tab.id)
        .collect();
    assert_eq!(tabs.len(), 2);

    // Dropped on the first Tab in the title bar while the second is shown,
    // and the second stays shown while it copies.
    let layout = window.host_window_mut().layout();
    let tab = (0..layout.title_bar.width())
        .step_by(4)
        .map(|x| (f64::from(x), 19.0))
        .find(|&(x, y)| layout.title_bar.hit(x, y) == Some(TitleBarHit::Tab(tabs[0])))
        .expect("the first Tab in the title bar");
    drop_at(&mut window, tab, &[shot]);
    window.pump_for(Duration::from_millis(300));
    assert!(!unwrapped(&window).contains("drops"), "{}", window.shown());

    // Back to the first: the path went there.
    key(&mut window, Key::PageUp, Mods::CTRL);
    let remote = drops_dir(&window, &first).join("shot.png");
    wait_for(&mut window, &format!("got={}", remote.display()));
}

#[test]
fn switching_tabs_while_a_drop_copies_does_not_change_where_it_goes() {
    let desk = desktop();
    let big = desk.path().join("big.bin");
    fs::write(&big, vec![1u8; 32 * 1024 * 1024]).unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let first = session_id(&window);
    read_to_space(&mut window, false);

    drop_at(&mut window, TERMINAL, &[big]);
    // At once, a new Tab is shown.
    let mut new_tab = typing("T").remove(0);
    new_tab.mods = Mods::CTRL | Mods::SHIFT;
    window.event(Event::Key(new_tab));
    window.wait_until("a second Session", |w| w.host.sessions().len() == 2);
    window.wait_for_prompt();
    let remote = drops_dir(&window, &first).join("big.bin");
    window.wait_until("the Drop", |_| remote.exists());
    window.pump_for(Duration::from_millis(300));
    assert!(
        !unwrapped(&window).contains("big.bin"),
        "{}",
        window.shown()
    );

    key(&mut window, Key::PageUp, Mods::CTRL);
    wait_for(&mut window, &format!("got={}", remote.display()));
}

#[test]
fn without_control_the_path_is_shown_and_not_typed() {
    let desk = desktop();
    let shot = desk.path().join("shot.png");
    fs::write(&shot, b"png").unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);

    // Another Client attaches, which takes Control.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let launcher = window.launcher();
    let (bridge, other) = runtime.block_on(async {
        let options = BridgeOptions {
            client: ClientIdentity::new("laptop"),
            request_timeout: TIMEOUT,
            ..BridgeOptions::default()
        };
        let bridge = Bridge::start(launcher, options).await.unwrap();
        let other = bridge
            .attach(
                &id,
                AttachOptions {
                    cols: 80,
                    rows: 24,
                    ..AttachOptions::default()
                },
            )
            .await
            .unwrap();
        (bridge, other)
    });
    window.pump_for(Duration::from_millis(300));
    let before = window.shown();

    drop_at(&mut window, TERMINAL, &[shot]);
    let remote = drops_dir(&window, &id).join("shot.png");
    window.wait_until("the path in a banner", |w| {
        banners(w)
            .iter()
            .any(|(_, text)| text.contains(&remote.display().to_string()))
    });
    assert!(remote.exists());
    // The Control bar shows above it.
    let (kind, text) = banners(&window)
        .into_iter()
        .find(|(_, text)| text.contains(&remote.display().to_string()))
        .unwrap();
    assert_eq!(kind, BannerKind::Info);
    assert!(text.contains("Control"), "{text}");
    window.pump_for(Duration::from_millis(300));
    assert!(
        !unwrapped(&window).contains("shot.png"),
        "{}",
        window.shown()
    );
    assert_eq!(window.shown(), before);

    // Its button copies the path.
    let index = window
        .host_window()
        .ui()
        .banners()
        .iter()
        .position(|banner| banner.text.contains(&remote.display().to_string()))
        .unwrap();
    let banner = window.host_window().ui().banners()[index].id;
    let layout = window.host_window_mut().layout();
    let notice = &layout.banners[index];
    let rect = notice.rect();
    let (x, y) = (rect.x..rect.x + rect.width)
        .map(|x| (f64::from(x), f64::from(rect.y + rect.height / 2)))
        .find(|&(x, y)| notice.hit(x, y) == Some(NoticeHit::Action("copy-path")))
        .expect("a Copy path button");
    window.event(Event::Pointer {
        event: neno_render::ui::PointerEvent::Pressed {
            x,
            y,
            button: neno_render::ui::PointerButton::Left,
            time: Duration::ZERO,
        },
        mods: Mods::empty(),
        scroll: None,
    });
    window.event(Event::Pointer {
        event: neno_render::ui::PointerEvent::Released {
            x,
            y,
            button: neno_render::ui::PointerButton::Left,
        },
        mods: Mods::empty(),
        scroll: None,
    });
    assert_eq!(
        window.clipboard(Clipboard::Standard),
        Some(remote.to_str().unwrap())
    );
    assert!(
        !window
            .host_window()
            .ui()
            .banners()
            .iter()
            .any(|b| b.id == banner)
    );

    runtime.block_on(async move {
        let mut other = other;
        let _ = other.detach(Duration::from_secs(2)).await;
        bridge.close().await;
    });
}

/// The Drop banner that shows `remote`'s path, once the Drop finished.
fn wait_for_drop_banner(window: &mut Window, remote: &Path) -> (BannerKind, String) {
    let path = remote.display().to_string();
    window.wait_until("the path in a banner", |w| {
        banners(w).iter().any(|(_, text)| text.contains(&path))
    });
    banners(window)
        .into_iter()
        .find(|(_, text)| text.contains(&path))
        .unwrap()
}

/// What Session `id` shows, scrollback included, to another Client that
/// attaches to it.
fn seen_by_another_client(window: &Window, id: &str) -> String {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let launcher = window.launcher();
    runtime.block_on(async {
        let options = BridgeOptions {
            client: ClientIdentity::new("laptop"),
            request_timeout: TIMEOUT,
            ..BridgeOptions::default()
        };
        let bridge = Bridge::start(launcher, options).await.unwrap();
        let mut other = bridge
            .attach(
                id,
                AttachOptions {
                    cols: 80,
                    rows: 24,
                    ..AttachOptions::default()
                },
            )
            .await
            .unwrap();
        let text = other.terminal().unwrap().text_with_scrollback().unwrap();
        let _ = other.detach(Duration::from_secs(2)).await;
        bridge.close().await;
        text
    })
}

#[test]
fn a_tab_closed_while_its_drop_copies_gets_the_path_in_a_banner_not_typed() {
    let desk = desktop();
    let big = desk.path().join("big.bin");
    fs::write(&big, vec![3u8; 64 * 1024 * 1024]).unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let first = session_id(&window);
    read_to_space(&mut window, false);
    // A second Tab keeps the window open; then back to the first.
    let mut new_tab = typing("T").remove(0);
    new_tab.mods = Mods::CTRL | Mods::SHIFT;
    window.event(Event::Key(new_tab));
    window.wait_until("a second Session", |w| w.host.sessions().len() == 2);
    window.wait_for_prompt();
    key(&mut window, Key::PageUp, Mods::CTRL);
    window.wait_for_text("\nREADY");

    drop_at(&mut window, TERMINAL, &[big]);
    // At once, the Tab is closed: its Session is detached, not ended.
    let mut close = typing("W").remove(0);
    close.mods = Mods::CTRL | Mods::SHIFT;
    window.event(Event::Key(close));
    assert_eq!(window.host_window().ui().title_bar().tabs().len(), 1);

    let remote = drops_dir(&window, &first).join("big.bin");
    let (kind, text) = wait_for_drop_banner(&mut window, &remote);
    assert_eq!(kind, BannerKind::Info);
    assert!(
        text.contains("not typed: its Session isn't attached in this window any more"),
        "{text}"
    );
    assert_eq!(fs::metadata(&remote).unwrap().len(), 64 * 1024 * 1024);
    let detached = window
        .host
        .sessions()
        .into_iter()
        .find(|s| s["session_id"] == first.as_str())
        .expect("the first Session goes on");
    assert_eq!(detached["attachers"], 0, "{detached:?}");
    // Nothing reached the program still waiting for it.
    let seen = seen_by_another_client(&window, &first);
    assert!(seen.lines().any(|line| line == "READY"), "{seen}");
    assert!(!seen.lines().any(|line| line.starts_with("got=")), "{seen}");
    assert!(!seen.contains("big.bin"), "{seen}");
}

#[test]
fn a_session_recovered_before_its_drop_arrives_gets_the_path_in_a_banner_not_typed() {
    let desk = desktop();
    let huge = desk.path().join("huge.bin");
    // Sparse, and over the size asked about: the Drop waits for the answer.
    fs::File::create(&huge)
        .unwrap()
        .set_len(LARGE + 1024)
        .unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);

    drop_at(&mut window, TERMINAL, &[huge]);
    let dialog = window.host_window().ui().dialog().expect("a question");
    assert_eq!(dialog.title(), "Drop huge.bin?");
    // Meanwhile the worker dies; the window attaches again, which Recovers
    // the Session in its next generation.
    window.host.interrupt(&id);
    window.wait_until("the Session Recovered", |w| {
        w.shown().contains("Recovered with a new shell")
    });
    window.wait_for_prompt();
    assert_eq!(
        window.host_window().ui().dialog().map(|d| d.title()),
        Some("Drop huge.bin?"),
        "the question waits through the Recovery"
    );
    window.click_dialog_button("Drop");

    let remote = drops_dir(&window, &id).join("huge.bin");
    let (kind, text) = wait_for_drop_banner(&mut window, &remote);
    assert_eq!(kind, BannerKind::Info);
    assert!(
        text.contains("not typed: its Session was Recovered meanwhile"),
        "{text}"
    );
    window.pump_for(Duration::from_millis(300));
    assert!(
        !unwrapped(&window).contains("huge.bin"),
        "{}",
        window.shown()
    );
}

#[test]
fn a_folder_is_asked_about_and_dropped_whole() {
    let desk = desktop();
    let project = desk.path().join("project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join("README"), b"read me").unwrap();
    fs::write(project.join("src/main.rs"), b"fn main() {}").unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);
    read_to_space(&mut window, false);

    drop_at(&mut window, TERMINAL, std::slice::from_ref(&project));
    let dialog = window.host_window().ui().dialog().expect("a question");
    assert_eq!(dialog.title(), "Drop project?");
    assert!(dialog.body().contains("2 files"), "{}", dialog.body());
    assert!(!drops_dir(&window, &id).join("project").exists());

    key(&mut window, Key::Enter, Mods::empty());
    let remote = drops_dir(&window, &id).join("project");
    wait_for(&mut window, &format!("got={}", remote.display()));
    assert_eq!(fs::read(remote.join("README")).unwrap(), b"read me");
    assert_eq!(
        fs::read(remote.join("src/main.rs")).unwrap(),
        b"fn main() {}"
    );
}

#[test]
fn a_folder_dropped_again_lands_beside_the_first_and_replaces_nothing() {
    let desk = desktop();
    let project = desk.path().join("project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join("README"), b"first").unwrap();
    fs::write(project.join("src/main.rs"), b"fn first() {}").unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);
    let drops = drops_dir(&window, &id);

    read_to_space(&mut window, false);
    drop_at(&mut window, TERMINAL, std::slice::from_ref(&project));
    key(&mut window, Key::Enter, Mods::empty());
    wait_for(
        &mut window,
        &format!("got={}", drops.join("project").display()),
    );

    // Changed since, and dropped again.
    fs::write(project.join("README"), b"second").unwrap();
    fs::write(project.join("src/main.rs"), b"fn second() {}").unwrap();
    window.type_text("clear\r");
    window.wait_until("a clear screen", |w| !w.shown().contains("READY"));
    read_to_space(&mut window, false);
    drop_at(&mut window, TERMINAL, std::slice::from_ref(&project));
    key(&mut window, Key::Enter, Mods::empty());
    wait_for(
        &mut window,
        &format!("got={}", drops.join("project-1").display()),
    );

    assert_eq!(fs::read(drops.join("project/README")).unwrap(), b"first");
    assert_eq!(
        fs::read(drops.join("project/src/main.rs")).unwrap(),
        b"fn first() {}"
    );
    assert_eq!(fs::read(drops.join("project-1/README")).unwrap(), b"second");
    assert_eq!(
        fs::read(drops.join("project-1/src/main.rs")).unwrap(),
        b"fn second() {}"
    );
    assert!(banners(&window).is_empty(), "{:?}", banners(&window));
}

#[test]
fn a_very_large_file_is_asked_about_and_can_be_left() {
    let desk = desktop();
    let huge = desk.path().join("huge.iso");
    let file = fs::File::create(&huge).unwrap();
    // Sparse: takes no room here.
    file.set_len(200 * 1024 * 1024).unwrap();
    let small = desk.path().join("small.txt");
    fs::write(&small, b"small").unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);
    read_to_space(&mut window, false);

    drop_at(&mut window, TERMINAL, &[huge, small]);
    let dialog = window.host_window().ui().dialog().expect("a question");
    assert_eq!(dialog.title(), "Drop huge.iso?");
    assert!(dialog.body().contains("200.0 MiB"), "{}", dialog.body());

    // The small one goes ahead meanwhile.
    let drops = drops_dir(&window, &id);
    wait_for(
        &mut window,
        &format!("got={}", drops.join("small.txt").display()),
    );
    key(&mut window, Key::Escape, Mods::empty());
    assert!(window.host_window().ui().dialog().is_none());
    window.pump_for(Duration::from_millis(300));
    assert!(!drops.join("huge.iso").exists());
    assert!(banners(&window).is_empty(), "{:?}", banners(&window));
}

#[test]
fn a_session_s_drops_go_when_it_ends() {
    let desk = desktop();
    let shot = desk.path().join("shot.png");
    fs::write(&shot, b"png").unwrap();
    let mut window = Window::open(800, 400);
    window.wait_for_prompt();
    let id = session_id(&window);
    read_to_space(&mut window, false);
    drop_at(&mut window, TERMINAL, &[shot]);
    let drops = drops_dir(&window, &id);
    wait_for(
        &mut window,
        &format!("got={}", drops.join("shot.png").display()),
    );

    window.type_text("exit\r");
    window.wait_until("the Drops folder to go", |_| !Path::new(&drops).exists());
}
