//! Releases side by side in a Host's window (ADR 0009), on a
//! headless window connected over SSH to a container Host (Seam 2 against
//! a real Host): the Update prompt, asked once per Host per Client release
//! with "Don't ask again for this Host"; the "Update neno-server" command;
//! "Update required" for a Host below the Client's floor, whose older
//! Sessions are listed but can't be attached; Moving a Session onto the
//! newer Release after a confirmation; and an older Client labelling newer
//! Sessions "needs neno X or newer".
//!
//! Two Releases: `NENO_SERVER_BIN` (the newer) and `NENO_OLDER_SERVER_BIN`.
//! Gated: runs only with `NENO_CONTAINER_TESTS=1`; `cargo xtask ci compat`
//! builds the Releases and sets all three (this target is in its
//! `COMPAT_TESTS`). Needs `ssh-keygen` and `ssh-keyscan`.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use common::local::LocalHost;
use common::window::Window;
use neno::app::Connector;
use neno_client_core::bridge::{BridgeOptions, ClientIdentity};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{LocalAccount, SshConfig};
use neno_render::ui::TitleBarHit;
use neno_test_hosts::{Distro, Host, TEST_USER};

use common::keys::{ctrl_shift, press};
use neno_vt::Key;

/// A started Host whose account is `lab` in a fresh `~/.ssh/config` (its
/// host key known), and the two Releases.
struct Lab {
    host: Host,
    home: tempfile::TempDir,
    older: ServerRelease,
    newer: ServerRelease,
}

fn release_from(path: &Path) -> ServerRelease {
    let output = Command::new(path).arg("version").output().expect("run it");
    let identity = String::from_utf8(output.stdout).unwrap();
    let id = identity
        .lines()
        .find_map(|line| line.strip_prefix("release-id: "))
        .expect("a release-id line")
        .to_owned();
    ServerRelease::from_binary(id, std::fs::read(path).unwrap()).expect("a Release")
}

impl Lab {
    fn start(distro: Distro) -> Option<Lab> {
        if !neno_test_hosts::enabled() {
            eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci compat`)");
            return None;
        }
        let older = release_from(&neno_test_hosts::older_server_bin());
        let newer = release_from(&neno_test_hosts::server_bin());
        assert!(neno_proto::release::compare(older.release_id(), newer.release_id()).is_lt());
        let host = Host::start(distro).expect("start the Host");
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let key = ssh.join("id_lab");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        host.authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        let port = host.ssh_addr().port();
        std::fs::write(
            ssh.join("config"),
            format!(
                "Host lab\n    HostName 127.0.0.1\n    Port {port}\n    User {TEST_USER}\n\
                 \x20   IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n    IdentityAgent none\n"
            ),
        )
        .unwrap();
        // As if the user had accepted it with `ssh lab` once.
        let scan = Command::new("ssh-keyscan")
            .args(["-p", &port.to_string(), "127.0.0.1"])
            .stderr(Stdio::null())
            .output()
            .expect("run ssh-keyscan");
        assert!(!scan.stdout.is_empty(), "ssh-keyscan found no host key");
        std::fs::write(ssh.join("known_hosts"), &scan.stdout).unwrap();
        Some(Lab {
            host,
            home,
            older,
            newer,
        })
    }

    fn older_client(&self) -> ClientRelease {
        ClientRelease::new(self.older.clone(), OLDEST_SUPPORTED_SERVER).unwrap()
    }

    fn newer_client(&self) -> ClientRelease {
        ClientRelease::new(self.newer.clone(), OLDEST_SUPPORTED_SERVER).unwrap()
    }

    /// A newer Client that no longer supports the older Release.
    fn newer_client_with_raised_floor(&self) -> ClientRelease {
        ClientRelease::new(self.newer.clone(), self.newer.release_id()).unwrap()
    }

    fn answers(&self) -> PathBuf {
        self.home.path().join(".local/state/neno/updates.json")
    }

    /// A window on `lab`, as a Client of `client`'s Release would open.
    fn window(&self, client: ClientRelease) -> Window {
        let connector = Connector::Hosts {
            // The Local Host isn't used here.
            local_env: Vec::new(),
            ssh_config: SshConfig {
                path: self.home.path().join(".ssh/config"),
                local: LocalAccount {
                    user: "alice".to_owned(),
                    home: self.home.path().to_owned(),
                    uid: 1000,
                    host_name: "desk.example.org".to_owned(),
                },
                neno_known_hosts: self.home.path().join(".config/neno/known_hosts"),
            },
            options: Box::new(HostSessionsOptions {
                client,
                install: InstallOptions::default(),
                bridge: BridgeOptions {
                    client: ClientIdentity::new("desk"),
                    request_timeout: common::window::TIMEOUT,
                    ..BridgeOptions::default()
                },
                answers: Some(self.answers()),
            }),
        };
        Window::open_through(
            connector,
            LocalHost::new(),
            ConfigHost::alias("lab"),
            900,
            600,
            |core| core,
        )
    }

    /// The Release directories on the Host.
    fn releases_on_host(&self) -> Vec<String> {
        let output = self
            .host
            .exec(TEST_USER, &["sh", "-c", "ls ~/.local/share/neno/releases"])
            .expect("exec");
        let mut ids: Vec<String> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        ids.sort();
        ids
    }
}

fn enter() -> neno_vt::KeyEvent {
    press(Key::Enter, "\r", None)
}

fn dialog_title(window: &Window) -> Option<String> {
    let dialog = window.host_window().ui().dialog()?;
    Some(dialog.title().to_owned())
}

fn tab_count(window: &Window) -> usize {
    window.host_window().ui().title_bar().tabs().len()
}

/// Waits for the active Tab's shell, which prints a prompt of its own
/// (`$ ` locally; the Host's default here).
fn wait_for_shell(window: &mut Window) {
    window.wait_until("a Tab with a shell", |w| {
        tab_count(w) > 0
            && w.host_window().ui().dialog().is_none()
            && w.shown().trim_end().ends_with('$')
    });
    window.run("echo ready-$((40+2))", "ready-42");
}

/// Runs a command from the palette by its title.
fn run_from_palette(window: &mut Window, query: &str, title: &str) {
    window.key(ctrl_shift('p'));
    window.type_text(query);
    let picker = window.host_window().ui().picker().expect("the palette");
    let selected = picker.selected().expect("a row");
    assert_eq!(picker.items()[selected].title, title);
    window.key(enter());
}

/// Opens the new-tab menu and waits for the Host's Sessions in it.
fn open_menu(window: &mut Window) -> Vec<String> {
    window.click_title_bar(TitleBarHit::NewTabMenu);
    window.wait_until("the Sessions in the menu", |w| {
        w.picker_rows()
            .is_some_and(|rows| !rows.iter().any(|r| r.starts_with("Looking for")))
    });
    window.picker_rows().unwrap()
}

fn the_update_prompt_and_moves(distro: Distro) {
    let Some(lab) = Lab::start(distro) else {
        return;
    };
    let old = lab.older.release_id().to_owned();
    let new = lab.newer.release_id().to_owned();

    // An older neno starts a Session on its own Release.
    let mut window = lab.window(lab.older_client());
    wait_for_shell(&mut window);
    window.run("echo first-$((6*7))", "first-42");
    window.close();

    // A newer neno asks before Updating; the window waits for the answer,
    // and declining keeps new Sessions on the older Release.
    let mut window = lab.window(lab.newer_client());
    window.wait_until("the Update prompt", |w| dialog_title(w).is_some());
    assert_eq!(
        dialog_title(&window).as_deref(),
        Some("Update neno-server on lab?")
    );
    let body = window
        .host_window()
        .ui()
        .dialog()
        .unwrap()
        .body()
        .to_owned();
    assert!(body.contains(&old) && body.contains(&new), "{body}");
    assert_eq!(tab_count(&window), 0);
    window.click_dialog_button("Don't ask again for this Host");
    wait_for_shell(&mut window);
    assert_eq!(
        lab.releases_on_host(),
        std::slice::from_ref(&old),
        "nothing was installed"
    );
    let answers = std::fs::read_to_string(lab.answers()).unwrap();
    assert!(answers.contains("\"never_ask\": true"), "{answers}");
    window.close();

    // Asked once: not again for this Host.
    let mut window = lab.window(lab.newer_client());
    wait_for_shell(&mut window);
    assert_eq!(dialog_title(&window), None);

    // The command Updates it anyway. New Sessions start on the new
    // Release; the Tab's Session keeps its own and can Move.
    run_from_palette(&mut window, "update neno", "Update neno-server");
    window.wait_until("the Update", |w| {
        w.host_window().ui().banners().iter().any(|b| {
            b.text
                .contains(&format!("neno-server {new} is installed on lab"))
        })
    });
    assert_eq!(lab.releases_on_host(), sorted(&[&old, &new]));

    // Moving the Tab's Session: confirmed first, then it comes back on
    // the newer Release in the same Tab.
    run_from_palette(&mut window, "move to", &format!("Move to {new}"));
    assert_eq!(
        dialog_title(&window),
        Some(format!("Move to neno-server {new}"))
    );
    let warning = window
        .host_window()
        .ui()
        .dialog()
        .unwrap()
        .body()
        .to_owned();
    assert!(warning.contains("ends the programs"), "{warning}");
    window.click_dialog_button("Move");
    window.wait_for_text(&format!("This Session was moved to neno-server {new}"));
    assert_eq!(tab_count(&window), 1);
    window.run("echo moved-$((6*7))", "moved-42");
    assert!(window.shown().contains("ready-42"), "the screen came back");

    // The older Sessions are in the new-tab menu, each with its Move.
    let rows = open_menu(&mut window);
    let move_row = rows
        .iter()
        .position(|r| r.starts_with(&format!("  Move to neno-server {new}")))
        .unwrap_or_else(|| panic!("no Move in {rows:?}"));
    window.click_picker_item(move_row);
    window.click_dialog_button("Move");
    window.wait_until("a second Tab", |w| tab_count(w) == 2);
    window.wait_for_text(&format!("This Session was moved to neno-server {new}"));
    window.run("echo again-$((6*7))", "again-42");
    window.close();

    // An older neno lists the newer Sessions as needing a newer neno.
    let mut window = lab.window(lab.older_client());
    wait_for_shell(&mut window);
    let rows = open_menu(&mut window);
    let needs = format!("(needs neno {new} or newer) [off]");
    assert!(
        rows.iter().filter(|r| r.ends_with(&needs)).count() == 2,
        "{rows:?}"
    );
    window.close();
}

fn a_host_below_the_floor(distro: Distro) {
    let Some(lab) = Lab::start(distro) else {
        return;
    };
    let new = lab.newer.release_id().to_owned();

    let mut window = lab.window(lab.older_client());
    wait_for_shell(&mut window);
    window.close();

    let mut window = lab.window(lab.newer_client_with_raised_floor());
    window.wait_until("Update required", |w| dialog_title(w).is_some());
    assert_eq!(dialog_title(&window).as_deref(), Some("Update required"));
    // There is no "don't ask": it can't be declined.
    let labels: Vec<String> = window
        .host_window()
        .ui()
        .dialog()
        .unwrap()
        .buttons()
        .iter()
        .map(|b| b.label.clone())
        .collect();
    assert_eq!(labels, ["Not now", "Update neno-server"]);
    window.click_dialog_button("Not now");
    assert!(
        window.shown().contains("Update required"),
        "{}",
        window.shown()
    );
    assert_eq!(tab_count(&window), 0);

    run_from_palette(&mut window, "update neno", "Update neno-server");
    wait_for_shell(&mut window);
    // The older Session is listed, can't be attached, and can Move.
    let rows = open_menu(&mut window);
    assert!(
        rows.iter()
            .any(|r| r.ends_with("(too old for this neno) [off]")),
        "{rows:?}"
    );
    assert!(
        rows.iter()
            .any(|r| r.starts_with(&format!("  Move to neno-server {new}"))),
        "{rows:?}"
    );
    window.close();
}

fn sorted(ids: &[&str]) -> Vec<String> {
    let mut ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    ids.sort();
    ids
}

#[test]
fn the_update_prompt_and_moves_in_a_window_on_almalinux_9() {
    the_update_prompt_and_moves(Distro::AlmaLinux9);
}

#[test]
fn a_host_below_the_floor_requires_an_update_in_a_window_on_almalinux_9() {
    a_host_below_the_floor(Distro::AlmaLinux9);
}

#[test]
fn the_update_prompt_and_moves_in_a_window_on_ubuntu_24_04() {
    the_update_prompt_and_moves(Distro::Ubuntu2404);
}
