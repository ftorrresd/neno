//! Updates and lost Sessions in a Host's window (ticket M30), on a
//! headless window against a Host on this computer (Seam 2). A local Host
//! has no Releases side by side; `releases_hosts.rs` runs the Update
//! prompt, Moves and older Clients against container Hosts.

mod common;

use common::keys::{ctrl_shift, press};
use common::local::LocalHost;
use common::window::Window;
use neno_client_core::config::Host;
use neno_render::ui::BannerKind;
use neno_vt::Key;

fn enter() -> neno_vt::KeyEvent {
    press(Key::Enter, "\r", None)
}

/// The banners' texts.
fn banners(window: &Window) -> Vec<String> {
    let banners = window.connection().ui().banners();
    banners.iter().map(|banner| banner.text.clone()).collect()
}

#[test]
fn update_neno_server_is_a_command_in_the_palette() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();

    window.key(ctrl_shift('p'));
    window.type_text("update neno");
    let picker = window.connection().ui().picker().expect("the palette");
    let selected = picker.selected().expect("a row");
    assert_eq!(picker.items()[selected].title, "Update neno-server");
    window.key(enter());

    // A Host on this computer runs its bridge without installing
    // Releases, so there is nothing to Update; the window says so.
    window.wait_until("a banner about the Update", |w| {
        banners(w).iter().any(|text| text.contains("neno-server"))
    });
    let text = banners(&window).join("\n");
    assert!(text.contains("lab"), "{text}");
    assert!(window.connection().ui().picker().is_none());
    window.run("echo still-$((6*7))", "still-42");
}

#[test]
fn sessions_lost_while_the_host_kept_running_are_reported_on_connect() {
    let local = LocalHost::new();
    let lost = local.create_session("lost");
    local.interrupt(&lost);

    let mut window = Window::open_on_local(local, Host::alias("lab"), 800, 500);
    window.wait_for_prompt();
    window.wait_until("the lost Session's banner", |w| {
        banners(w)
            .iter()
            .any(|text| text.contains("A Session on lab stopped while the Host kept running"))
    });
    let banner = window
        .connection()
        .ui()
        .banners()
        .iter()
        .find(|banner| banner.text.contains("stopped while"))
        .cloned()
        .unwrap();
    assert_eq!(banner.kind, BannerKind::Warning);
    let action = banner.actions.first().expect("a Details button");

    // Details: which Session, and what the Host's doctor found.
    window.click_banner_action(banner.id, action.id);
    let dialog = window.connection().ui().dialog().expect("the details");
    assert!(dialog.body().contains("lost"), "{}", dialog.body());
    window.key(enter());
    assert!(window.connection().ui().dialog().is_none());
}
