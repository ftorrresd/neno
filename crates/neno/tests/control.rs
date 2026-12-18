//! Control in the window (ticket 29), on a headless window (Seam 2: what
//! the window shows and does), against a Host on this computer: another
//! Client taking Control makes the Tab read-only under a Control bar,
//! "Take back" (the bar's button or the palette) brings Control back, and
//! a Tab reattached after a lost link stays read-only if another Client
//! took Control meanwhile.

mod common;

use std::time::Duration;

use common::keys::{ctrl_shift, press, typing};
use common::window::{TIMEOUT, Window};
use neno_client_core::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeOptions, ClientIdentity, SessionEvent,
};
use neno_client_core::config::Host;
use neno_client_core::connection::ReconnectPolicy;
use neno_platform::Event;
use neno_render::Frame;
use neno_render::ui::{Banner, BannerKind, NoticeHit, PointerButton, PointerEvent};
use neno_vt::{Key, Mods};
use tokio::runtime::Runtime;

/// Another computer, "laptop", attached to the window's Session: it holds
/// Control until the window takes it back.
struct Laptop {
    runtime: Runtime,
    bridge: Option<Bridge>,
    session: Option<AttachedSession>,
}

impl Laptop {
    fn attach(window: &mut Window) -> Laptop {
        let session_id = window.host.sessions()[0]["session_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let runtime = Runtime::new().unwrap();
        let launcher = window.launcher();
        let (bridge, session) = runtime.block_on(async {
            let options = BridgeOptions {
                client: ClientIdentity::new("laptop"),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            };
            let bridge = Bridge::start(launcher, options).await.unwrap();
            let session = bridge
                .attach(
                    &session_id,
                    AttachOptions {
                        cols: 80,
                        rows: 24,
                        ..AttachOptions::default()
                    },
                )
                .await
                .unwrap();
            (bridge, session)
        });
        assert!(session.in_control(), "the latest attach takes Control");
        Laptop {
            runtime,
            bridge: Some(bridge),
            session: Some(session),
        }
    }

    /// Reads the laptop's events until it has lost Control.
    fn wait_until_read_only(&mut self) {
        let session = self.session.as_mut().unwrap();
        self.runtime.block_on(async {
            tokio::time::timeout(TIMEOUT, async {
                while session.in_control() {
                    match session.next_event().await {
                        Some(SessionEvent::Control { .. }) | Some(_) => {}
                        None => panic!("the laptop's Session went"),
                    }
                }
            })
            .await
            .expect("the laptop loses Control");
        });
        assert_eq!(session.holder(), "desk");
    }
}

impl Drop for Laptop {
    fn drop(&mut self) {
        let (mut session, bridge) = (self.session.take(), self.bridge.take());
        self.runtime.block_on(async {
            if let Some(session) = session.as_mut() {
                let _ = session.detach(Duration::from_secs(2)).await;
            }
            if let Some(bridge) = bridge {
                bridge.close().await;
            }
        });
    }
}

/// The banner shown under the title bar, if any, other than the config
/// file's.
fn banner(window: &Window) -> Option<Banner> {
    window.connection().ui().banners().first().cloned()
}

fn control_bar(window: &Window) -> Option<Banner> {
    banner(window).filter(|banner| banner.kind == BannerKind::Control)
}

fn read_only_tab(window: &Window) -> bool {
    window.connection().ui().title_bar().tabs()[0].read_only
}

/// Clicks the button `action` on the first banner.
fn click_banner_action(window: &mut Window, action: &'static str) {
    let layout = window.connection_mut().layout();
    let banner = layout.banners.first().expect("a banner");
    let rect = banner.rect();
    let y = f64::from(rect.y + rect.height / 2);
    let x = (rect.x..rect.x + rect.width)
        .map(f64::from)
        .find(|&x| banner.hit(x, y) == Some(NoticeHit::Action(action)))
        .expect("the button");
    for event in [
        PointerEvent::Moved { x, y },
        PointerEvent::Pressed {
            x,
            y,
            button: PointerButton::Left,
            time: Duration::from_secs(1),
        },
        PointerEvent::Released {
            x,
            y,
            button: PointerButton::Left,
        },
    ] {
        window.event(Event::Pointer {
            event,
            mods: Mods::empty(),
            scroll: None,
        });
    }
}

/// The palette's rows' titles for `query`; the palette stays open.
fn palette_titles(window: &mut Window, query: &str) -> Vec<String> {
    window.key(ctrl_shift('p'));
    for key in typing(query) {
        window.key(key);
    }
    let picker = window.connection().ui().picker().expect("the palette");
    picker
        .items()
        .iter()
        .map(|item| item.title.clone())
        .collect()
}

fn escape() -> neno_vt::KeyEvent {
    press(Key::Escape, "\x1b", None)
}

#[test]
fn another_computer_taking_control_makes_the_tab_read_only_under_a_control_bar() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();
    assert_eq!(banner(&window), None);
    assert!(!read_only_tab(&window));

    let _laptop = Laptop::attach(&mut window);
    window.wait_until("the Control bar", |w| control_bar(w).is_some());
    let bar = control_bar(&window).unwrap();
    assert_eq!(bar.text, "Controlled from laptop");
    let buttons: Vec<_> = bar.actions.iter().map(|a| a.label.as_str()).collect();
    assert_eq!(buttons, ["Take back"]);
    assert!(read_only_tab(&window), "the Tab is marked read-only");

    // What is typed doesn't reach the Session.
    window.type_text("echo ro-$((1+1))\r");
    window.pump_for(Duration::from_millis(300));
    assert!(!window.shown().contains("ro-2"), "{}", window.shown());
}

#[test]
fn take_back_moves_control_here_and_the_bar_goes() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();
    let mut laptop = Laptop::attach(&mut window);
    window.wait_until("the Control bar", |w| control_bar(w).is_some());

    click_banner_action(&mut window, "take-back");
    window.wait_until("the Control bar to go", |w| banner(w).is_none());
    assert!(!read_only_tab(&window));
    laptop.wait_until_read_only();

    // Typing reaches the Session again.
    window.run("echo back-$((40+2))", "back-42");
}

#[test]
fn take_back_control_is_in_the_palette_only_in_a_read_only_tab() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();
    let titles = palette_titles(&mut window, "control");
    assert!(
        !titles.contains(&"Take back Control".to_owned()),
        "{titles:?}"
    );
    window.key(escape());

    let mut laptop = Laptop::attach(&mut window);
    window.wait_until("the Control bar", |w| control_bar(w).is_some());
    let titles = palette_titles(&mut window, "control");
    assert_eq!(
        titles.first().map(String::as_str),
        Some("Take back Control")
    );
    window.key(press(Key::Enter, "", None));

    window.wait_until("the Control bar to go", |w| banner(w).is_none());
    laptop.wait_until_read_only();
    window.run("echo palette-$((40+2))", "palette-42");
}

#[test]
fn switching_tabs_shows_each_tabs_own_control_state() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();
    let _laptop = Laptop::attach(&mut window);
    window.wait_until("the Control bar", |w| control_bar(w).is_some());

    // A second Tab, on a new Session: this Client holds its Control.
    window.key(ctrl_shift('t'));
    window.wait_until("a second Tab", |w| {
        w.connection().ui().title_bar().tabs().len() == 2
    });
    window.wait_for_prompt();
    assert_eq!(banner(&window), None);

    // Back to the first: read-only again.
    let mut previous = press(Key::PageUp, "", None);
    previous.mods = Mods::CTRL;
    window.key(previous);
    window.wait_until("the Control bar", |w| control_bar(w).is_some());
}

/// A window that tries to reconnect `first_delay` after its link drops.
fn window_reconnecting_after(first_delay: Duration) -> Window {
    let policy = ReconnectPolicy {
        first_delay,
        max_delay: first_delay,
        heartbeat_interval: Duration::from_millis(500),
        heartbeat_timeout: Duration::from_secs(2),
    };
    Window::open_with(Host::alias("lab"), 800, 500, |core| {
        core.with_reconnect_policy(policy)
    })
}

fn reconnecting(window: &Window) -> bool {
    window.connection().ui().title_bar().status() == Some("reconnecting")
}

#[test]
fn while_the_host_is_disconnected_typing_is_off_and_the_window_says_why() {
    let mut window = window_reconnecting_after(Duration::from_secs(4));
    window.wait_for_prompt();
    window.run("echo before-$((40+2))", "before-42");

    window.host.cut_bridges();
    window.wait_until("reconnecting", reconnecting);
    // The Connection's banner says why (ticket 27), and no Control bar
    // shows meanwhile.
    let banners = window.connection().ui().banners().to_vec();
    assert_eq!(banners.len(), 1, "{banners:?}");
    assert!(
        banners[0]
            .text
            .starts_with("The connection to lab was lost"),
        "{banners:?}"
    );
    assert!(!read_only_tab(&window));
    // The Tab still shows its Session's last screen, and typing is off.
    assert!(window.shown().contains("before-42"), "{}", window.shown());
    let shown = window.shown();
    window.type_text("echo after\r");
    window.pump_for(Duration::from_millis(300));
    assert!(reconnecting(&window), "still reconnecting");
    assert_eq!(window.shown(), shown);
}

#[test]
fn a_tab_whose_session_another_computer_took_during_an_outage_is_read_only() {
    let mut window = window_reconnecting_after(Duration::from_secs(2));
    window.wait_for_prompt();

    window.host.cut_bridges();
    window.wait_until("reconnecting", reconnecting);
    // The laptop attaches while the window is away, which takes Control.
    let _laptop = Laptop::attach(&mut window);

    // The window's resumed attach leaves Control with the laptop.
    window.wait_until("the Control bar", |w| control_bar(w).is_some());
    assert_eq!(control_bar(&window).unwrap().text, "Controlled from laptop");
    assert!(read_only_tab(&window));
    assert!(!reconnecting(&window));
}

/// Compares the window's screen with `tests/golden/<name>.png` (`cargo
/// xtask golden --update` rewrites it).
fn check_golden(window: &Window, name: &str) {
    let (width, height) = window.surface.size;
    let frame = Frame::from_pixels(width, height, window.surface.screen.clone());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    if let Err(error) = neno_render::golden::check(&dir, name, &frame) {
        panic!("{error}");
    }
}

#[test]
fn the_control_bar_golden() {
    let mut window = Window::open(720, 420);
    window.wait_for_prompt();
    let _laptop = Laptop::attach(&mut window);
    window.wait_until("the Control bar", |w| control_bar(w).is_some());
    window.pump_for(Duration::from_millis(300));
    check_golden(&window, "control_bar");
}
