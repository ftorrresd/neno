//! A window logging in to a real Host (container sshd) through its dialogs:
//! a new host key, passwords, key passphrases, keyboard-interactive rounds
//! with a one-time code asked again after a reconnect, a changed host key,
//! and installation errors with their explanations; with several Windows,
//! the login asks in the Window that added the Host. The window draws into
//! a headless surface; the test types into its dialogs as a user would.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh-keygen`.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::keys::{press, release, typing};
use common::window::Headless;
use neno::app::{Client, Closing, Connector, Core, Desktop, HostWindow, Look, Surface};
use neno_client_core::bridge::{BridgeOptions, ClientIdentity};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::connection::ReconnectPolicy;
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{LocalAccount, Passwords, SshConfig};
use neno_platform::{Event, WindowId, WindowOptions};
use neno_render::Fonts;
use neno_render::ui::{DialogFocus, NoticeHit, PointerButton, PointerEvent};
use neno_test_hosts::{Distro, Host, HostOptions, TEST_USER};
use neno_vt::{Key, Mods};

const TIMEOUT: Duration = Duration::from_secs(60);

/// SSH keepalives every second, two missed in a row is a dead link. A
/// connect step may take 10 s (a refused password takes sshd a few).
const QUICK_SSH: &str =
    "    ServerAliveInterval 1\n    ServerAliveCountMax 2\n    ConnectTimeout 10\n";

/// A started Host and a home directory whose `~/.ssh/config` names it
/// `lab`.
struct Fixture {
    host: Host,
    home: tempfile::TempDir,
}

impl Fixture {
    fn start(options: &HostOptions) -> Option<Fixture> {
        if !neno_test_hosts::enabled() {
            eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
            return None;
        }
        let host = Host::start_with(Distro::AlmaLinux9, options).expect("start the Host");
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".ssh")).unwrap();
        Some(Fixture { host, home })
    }

    fn ssh_dir(&self) -> PathBuf {
        self.home.path().join(".ssh")
    }

    fn neno_known_hosts(&self) -> PathBuf {
        self.home.path().join("neno/known_hosts")
    }

    /// Writes `~/.ssh/config` with `lab` and `settings`.
    fn write_config(&self, settings: &str) {
        std::fs::write(
            self.ssh_dir().join("config"),
            format!(
                "Host lab\n    HostName 127.0.0.1\n    Port {}\n    User {TEST_USER}\n    \
                 IdentityAgent none\n{QUICK_SSH}{settings}",
                self.host.ssh_addr().port()
            ),
        )
        .unwrap();
    }

    /// A key pair in `~/.ssh/<name>` (encrypted with `passphrase` unless
    /// empty), authorized on the Host.
    fn authorize_new_key(&self, name: &str, passphrase: &str) -> PathBuf {
        let key = self.ssh_dir().join(name);
        keygen(&key, passphrase);
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        self.host
            .authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        key
    }

    fn sh(&self, user: &str, script: &str) -> String {
        let output = self.host.exec(user, &["sh", "-c", script]).expect("exec");
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// The fingerprints of the Host's own keys.
    fn host_fingerprints(&self) -> String {
        self.sh(
            "root",
            "for k in /etc/ssh/ssh_host_*_key.pub; do ssh-keygen -lf $k; done",
        )
    }

    fn set_password(&self, password: &str) {
        self.sh(
            "root",
            &format!("printf '%s:%s\\n' {TEST_USER} '{password}' | chpasswd"),
        );
    }

    fn connector(&self) -> Connector {
        Connector::Hosts {
            // The Local Host isn't used here.
            local_env: Vec::new(),
            ssh_config: SshConfig {
                path: self.ssh_dir().join("config"),
                local: LocalAccount {
                    user: "alice".to_owned(),
                    home: self.home.path().to_owned(),
                    uid: 1000,
                    host_name: "desk.example.org".to_owned(),
                },
                neno_known_hosts: self.neno_known_hosts(),
            },
            options: Box::new(HostSessionsOptions {
                client: ClientRelease::new(release_under_test(), OLDEST_SUPPORTED_SERVER)
                    .expect("a Client Release"),
                install: InstallOptions::default(),
                bridge: BridgeOptions {
                    client: ClientIdentity::new("desk"),
                    request_timeout: TIMEOUT,
                    ..BridgeOptions::default()
                },
                answers: None,
            }),
        }
    }

    fn open(&self) -> Window {
        Window::open(self.connector())
    }
}

fn keygen(key: &Path, passphrase: &str) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", passphrase, "-C", "", "-f"])
        .arg(key)
        .status()
        .expect("run ssh-keygen");
    assert!(status.success());
}

fn release_under_test() -> ServerRelease {
    let path = neno_test_hosts::server_bin();
    let output = Command::new(&path).arg("version").output().expect("run it");
    let release_id = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("release-id: ").map(str::to_owned))
        .expect("a release-id line");
    ServerRelease::from_binary(release_id, std::fs::read(&path).unwrap()).expect("a Release")
}

fn unique_password() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("Pw-{nanos:x}-{}", std::process::id())
}

/// A window on `lab`, drawn into a headless surface; the test plays the
/// event loop.
struct Window {
    _core: Core,
    wakes: Receiver<()>,
    surface: Headless,
    host_window: Option<HostWindow>,
    /// Every title-bar status seen, in order, without repeats.
    statuses: Vec<Option<String>>,
}

impl Window {
    fn open(connector: Connector) -> Window {
        let (tx, wakes) = channel();
        let core = Core::new(
            connector,
            Arc::new(move || {
                let _ = tx.send(());
            }),
        )
        .expect("start the client core")
        .with_reconnect_policy(ReconnectPolicy {
            first_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(2),
            heartbeat_interval: Duration::from_secs(1),
            heartbeat_timeout: Duration::from_secs(2),
        })
        .with_passwords(Passwords::new());
        let mut surface = Headless::new(900, 560);
        let connection = HostWindow::open(
            &core,
            ConfigHost::alias("lab"),
            Fonts::embedded(),
            &Look::default(),
            &mut surface,
        );
        let mut window = Window {
            _core: core,
            wakes,
            surface,
            host_window: Some(connection),
            statuses: Vec::new(),
        };
        window.note_status();
        window
    }

    fn host_window(&self) -> &HostWindow {
        self.host_window.as_ref().expect("open")
    }

    fn event(&mut self, event: Event) {
        let connection = self.host_window.as_mut().expect("open");
        connection.event(event, &mut self.surface);
        self.draw();
    }

    fn draw(&mut self) {
        if std::mem::take(&mut self.surface.redraw) {
            let connection = self.host_window.as_mut().expect("open");
            connection.event(Event::Redraw, &mut self.surface);
        }
        self.note_status();
    }

    fn note_status(&mut self) {
        let status = self
            .host_window()
            .ui()
            .title_bar()
            .status()
            .map(str::to_owned);
        if self.statuses.last() != Some(&status) {
            self.statuses.push(status);
        }
    }

    fn pump(&mut self, wait: Duration) {
        if self.wakes.recv_timeout(wait).is_ok() {
            while self.wakes.try_recv().is_ok() {}
            let connection = self.host_window.as_mut().expect("open");
            connection.woken(&mut self.surface);
            self.draw();
        }
    }

    fn shown(&self) -> String {
        self.host_window().shown_text()
    }

    fn wait_until(&mut self, what: &str, check: impl Fn(&Window) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !check(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; the window shows:\n{}\ndialog: {:?}\nstatuses: {:?}",
                self.shown(),
                self.host_window()
                    .ui()
                    .dialog()
                    .map(|d| (d.title(), d.body())),
                self.statuses,
            );
            self.pump(Duration::from_millis(50));
        }
    }

    fn status(&self) -> Option<&str> {
        self.host_window().ui().title_bar().status()
    }

    /// Waits for a dialog titled `title`, and returns its body, detail and
    /// error.
    fn wait_for_dialog(&mut self, title: &str) -> String {
        self.wait_until(&format!("the dialog {title:?}"), |w| {
            w.host_window()
                .ui()
                .dialog()
                .is_some_and(|d| d.title() == title)
        });
        let dialog = self.host_window().ui().dialog().unwrap();
        format!(
            "{}\n{}\n{}",
            dialog.body(),
            dialog.detail().unwrap_or_default(),
            dialog.error().unwrap_or_default()
        )
    }

    fn key(&mut self, key: Key) {
        let event = press(key, "", None);
        self.event(Event::Key(event.clone()));
        self.event(Event::Key(release(&event)));
    }

    fn type_text(&mut self, text: &str) {
        for key in typing(text) {
            self.event(Event::Key(key));
        }
    }

    /// Focuses the dialog's button labelled `label` and presses it.
    fn press_button(&mut self, label: &str) {
        let index = self
            .host_window()
            .ui()
            .dialog()
            .expect("a dialog")
            .buttons()
            .iter()
            .position(|b| b.label == label)
            .unwrap_or_else(|| panic!("no button {label:?}"));
        for _ in 0..10 {
            if self.host_window().ui().dialog().unwrap().focus() == Some(DialogFocus::Button(index))
            {
                break;
            }
            self.key(Key::Tab);
        }
        self.key(Key::Enter);
    }

    /// Clicks the connection banner's button `action`.
    fn click_banner(&mut self, action: &'static str) {
        let layout = self.host_window.as_mut().expect("open").layout();
        let banner = layout.banners.first().expect("a banner").clone();
        let rect = banner.rect();
        let y = f64::from(rect.y) + f64::from(rect.height) / 2.0;
        let x = (rect.x..rect.x + rect.width)
            .rev()
            .map(f64::from)
            .find(|&x| banner.hit(x, y) == Some(NoticeHit::Action(action)))
            .unwrap_or_else(|| panic!("no banner button {action:?}"));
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
            self.event(Event::Pointer {
                event,
                mods: Mods::empty(),
                scroll: None,
            });
        }
    }

    fn wait_for_prompt(&mut self) {
        self.wait_until("a shell prompt", |w| {
            w.status().is_none()
                && w.host_window().ui().dialog().is_none()
                && w.shown().lines().any(|line| line.contains(TEST_USER))
        });
    }

    /// Types `command` until `output` shows (typing is refused while the
    /// Session attaches again).
    fn run(&mut self, command: &str, output: &str) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.type_text(&format!("{command}\r"));
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until {
                self.pump(Duration::from_millis(50));
                if self.shown().contains(output) {
                    return;
                }
            }
            assert!(Instant::now() < deadline, "{}", self.shown());
        }
    }

    fn close(&mut self) {
        let closing: Closing = self.host_window.take().expect("open").close();
        let deadline = Instant::now() + TIMEOUT;
        while !closing.is_done() {
            assert!(Instant::now() < deadline, "never finished closing");
            let _ = self.wakes.recv_timeout(Duration::from_millis(50));
        }
    }
}

/// Every file under `dir`, read.
fn files_under(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_under(&path));
        } else if let Ok(bytes) = std::fs::read(&path) {
            found.push((path, bytes));
        }
    }
    found
}

#[test]
fn a_new_host_key_and_a_password_are_asked_in_dialogs_on_almalinux_9() {
    let options = HostOptions {
        sshd_args: vec!["-o".to_owned(), "PasswordAuthentication=yes".to_owned()],
        ..HostOptions::default()
    };
    let Some(fixture) = Fixture::start(&options) else {
        return;
    };
    let password = unique_password();
    fixture.set_password(&password);
    fixture.write_config("    PubkeyAuthentication no\n    PreferredAuthentications password\n");
    let fingerprints = fixture.host_fingerprints();
    let mut window = fixture.open();

    let text = window.wait_for_dialog("Trust the host key of lab?");
    let shown = text
        .split_whitespace()
        .find(|word| word.starts_with("SHA256:"))
        .expect("a fingerprint");
    assert!(fingerprints.contains(shown), "{shown} in {fingerprints}");
    assert_eq!(window.status(), Some("connecting"));
    window.press_button("Trust and connect");

    // A wrong password first: asked again, saying so.
    let text = window.wait_for_dialog("Log in to lab");
    assert!(text.contains("asks for neno-test's password"), "{text}");
    assert_eq!(window.status(), Some("authenticating"));
    window.type_text("not the password\r");
    window.wait_until("the password asked again", |w| {
        w.host_window()
            .ui()
            .dialog()
            .is_some_and(|d| d.error() == Some("Wrong password. Try again."))
    });
    window.type_text(&format!("{password}\r"));
    window.wait_for_prompt();
    window.run("echo logged-in-$((20+22))", "logged-in-42");
    assert!(
        window
            .statuses
            .iter()
            .any(|s| s.as_deref() == Some("installing")),
        "{:?}",
        window.statuses
    );
    let known = std::fs::read_to_string(fixture.neno_known_hosts()).unwrap();
    assert!(known.contains(&format!("[127.0.0.1]:{}", fixture.host.ssh_addr().port())));
    window.close();

    // The password was never written down on this side.
    for (path, bytes) in files_under(fixture.home.path()) {
        assert!(
            !String::from_utf8_lossy(&bytes).contains(&password),
            "{} holds the password",
            path.display()
        );
    }
}

/// ssh_config directives neno doesn't honour are named in the window, not
/// only on its standard error (which a desktop launch never shows).
#[test]
fn ssh_config_directives_neno_does_not_honour_are_named_in_the_window_on_almalinux_9() {
    let Some(fixture) = Fixture::start(&HostOptions::default()) else {
        return;
    };
    fixture.authorize_new_key("id_lab", "");
    fixture.write_config(
        "    IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n    \
         ProxyJump bastion.example.org\n    ControlMaster auto\n",
    );
    let mut window = fixture.open();
    window.wait_for_dialog("Trust the host key of lab?");
    window.press_button("Trust and connect");
    window.wait_for_prompt();

    let banners: Vec<String> = window
        .host_window()
        .ui()
        .banners()
        .iter()
        .map(|banner| banner.text.clone())
        .collect();
    let warning = banners
        .iter()
        .find(|text| text.contains("ProxyJump"))
        .unwrap_or_else(|| panic!("no banner names ProxyJump: {banners:?}"));
    assert!(warning.starts_with("~/.ssh/config for lab: "), "{warning}");
    assert!(
        warning.contains("connects to the Host directly"),
        "{warning}"
    );
    assert!(warning.contains("ControlMaster"), "{warning}");
    window.close();
}

#[test]
fn a_changed_host_key_blocks_the_window_until_it_is_trusted_on_almalinux_9() {
    let Some(fixture) = Fixture::start(&HostOptions::default()) else {
        return;
    };
    fixture.authorize_new_key("id_lab", "");
    fixture.write_config("    IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n");
    // OpenSSH's known_hosts holds another ed25519 key for the Host.
    let impostor = fixture.home.path().join("impostor");
    keygen(&impostor, "");
    let old = std::fs::read_to_string(impostor.with_extension("pub")).unwrap();
    let port = fixture.host.ssh_addr().port();
    let openssh = fixture.ssh_dir().join("known_hosts");
    std::fs::write(&openssh, format!("[127.0.0.1]:{port} {}", old.trim())).unwrap();
    let fingerprints = fixture.host_fingerprints();
    let mut window = fixture.open();

    let text = window.wait_for_dialog("The host key of lab has changed");
    assert_eq!(window.status(), Some("failed"));
    assert!(
        text.contains(&format!("ssh-keygen -R '[127.0.0.1]:{port}' -f")),
        "{text}"
    );
    let shown = text
        .split_whitespace()
        .find(|word| word.starts_with("SHA256:"))
        .expect("a fingerprint");
    assert!(fingerprints.contains(shown), "{shown} in {fingerprints}");

    // Enter keeps the old key: the window stays blocked, and says why.
    window.key(Key::Enter);
    assert!(window.host_window().ui().dialog().is_none());
    window.pump(Duration::from_millis(500));
    assert_eq!(window.status(), Some("failed"));
    assert!(window.shown().contains("Could not connect to lab"));
    assert!(window.shown().contains("ssh-keygen -R"));
    assert!(!fixture.neno_known_hosts().exists());

    // Its banner opens the dialog again, where the new key is trusted.
    window.click_banner("review-host-key");
    window.wait_for_dialog("The host key of lab has changed");
    window.press_button("Trust the new key");
    window.wait_for_prompt();
    window.run("echo trusted-$((3*3))", "trusted-9");
    window.close();

    // neno's own file holds the new key; OpenSSH's is left alone.
    let known = std::fs::read_to_string(fixture.neno_known_hosts()).unwrap();
    assert!(known.contains(&format!("[127.0.0.1]:{port}")), "{known}");
    let openssh_now = std::fs::read_to_string(&openssh).unwrap();
    assert_eq!(openssh_now, format!("[127.0.0.1]:{port} {}", old.trim()));
}

#[test]
fn a_key_passphrase_is_asked_in_a_dialog_on_almalinux_9() {
    let Some(fixture) = Fixture::start(&HostOptions::default()) else {
        return;
    };
    let passphrase = "correct horse battery";
    fixture.authorize_new_key("id_locked", passphrase);
    fixture.write_config("    IdentityFile ~/.ssh/id_locked\n    IdentitiesOnly yes\n");
    let mut window = fixture.open();
    window.wait_for_dialog("Trust the host key of lab?");
    window.press_button("Trust and connect");

    let text = window.wait_for_dialog("Unlock id_locked");
    assert!(text.contains("is encrypted"), "{text}");
    window.type_text("wrong\r");
    window.wait_until("the passphrase asked again", |w| {
        w.host_window()
            .ui()
            .dialog()
            .is_some_and(|d| d.error() == Some("Wrong passphrase. Try again."))
    });
    window.type_text(&format!("{passphrase}\r"));
    window.wait_for_prompt();
    window.run("echo unlocked-$((5+5))", "unlocked-10");
    window.close();
}

/// sshd asking keyboard-interactive rounds.
const KEYBOARD_INTERACTIVE: &[&str] = &[
    "-o",
    "ChallengeResponseAuthentication=yes",
    "-o",
    "KbdInteractiveAuthentication=yes",
];

const CODE: &str = "135791";

/// Makes sshd's PAM stack ask for the account's password, then for the
/// one-time code [`CODE`] (`pam_stress` asks, `pam_exec` checks).
fn require_password_and_code(fixture: &Fixture, password: &str) {
    fixture.set_password(password);
    let script = format!(
        r#"set -e
cat > /usr/local/bin/neno-expect <<'END'
#!/bin/sh
answer=$(tr -d '\000')
[ "$answer" = "$1" ]
END
chmod 755 /usr/local/bin/neno-expect
{{
echo 'auth requisite pam_unix.so'
echo 'auth requisite pam_stress.so'
echo 'auth requisite pam_exec.so type=auth expose_authtok quiet /usr/local/bin/neno-expect {CODE}'
echo 'auth sufficient pam_permit.so'
cat /etc/pam.d/sshd
}} > /tmp/sshd.pam
mv /tmp/sshd.pam /etc/pam.d/sshd
"#
    );
    fixture.sh("root", &script);
}

/// The open dialog's field labels.
fn field_labels(window: &Window) -> Vec<String> {
    window
        .host_window()
        .ui()
        .dialog()
        .map(|d| d.fields().iter().map(|f| f.label.clone()).collect())
        .unwrap_or_default()
}

fn wait_for_code_round(window: &mut Window) {
    window.wait_until("the one-time code round", |w| {
        field_labels(w).iter().any(|label| label.contains("STRESS"))
    });
}

#[test]
fn keyboard_interactive_rounds_and_a_fresh_one_time_code_after_a_reconnect_on_almalinux_9() {
    let options = HostOptions {
        sshd_args: KEYBOARD_INTERACTIVE.iter().map(|a| a.to_string()).collect(),
        ..HostOptions::default()
    };
    let Some(fixture) = Fixture::start(&options) else {
        return;
    };
    let password = unique_password();
    require_password_and_code(&fixture, &password);
    fixture.write_config(
        "    PubkeyAuthentication no\n    PreferredAuthentications keyboard-interactive\n",
    );
    let mut window = fixture.open();
    window.wait_for_dialog("Trust the host key of lab?");
    window.press_button("Trust and connect");

    // Round one: the password; round two: the code.
    window.wait_until("the password round", |w| {
        let labels = field_labels(w);
        !labels.is_empty() && !labels.iter().any(|label| label.contains("STRESS"))
    });
    assert!(
        window
            .host_window()
            .ui()
            .dialog()
            .unwrap()
            .field(0)
            .unwrap()
            .is_secret()
    );
    window.type_text(&format!("{password}\r"));
    wait_for_code_round(&mut window);
    window.type_text(&format!("{CODE}\r"));
    window.wait_for_prompt();
    window.run("echo mfa-$((2*3))", "mfa-6");

    // The network drops: reconnecting asks for a fresh code (the password
    // comes from memory).
    fixture.host.cut_network().unwrap();
    window.wait_until("reconnecting", |w| w.status() == Some("reconnecting"));
    assert!(window.shown().contains("mfa-6"), "the screen stays up");
    fixture.host.restore_network().unwrap();
    wait_for_code_round(&mut window);
    assert!(
        field_labels(&window).iter().all(|l| l.contains("STRESS")),
        "the password is remembered: {:?}",
        field_labels(&window)
    );
    window.type_text(&format!("{CODE}\r"));
    window.wait_until("connected again", |w| w.status().is_none());
    window.run("echo again-$((3*3))", "again-9");

    // A code not given leaves the window needing authentication until the
    // user logs in again from its banner.
    fixture.host.cut_network().unwrap();
    window.wait_until("reconnecting", |w| w.status() == Some("reconnecting"));
    fixture.host.restore_network().unwrap();
    wait_for_code_round(&mut window);
    window.key(Key::Escape);
    window.wait_until("needing authentication", |w| {
        w.status() == Some("needs authentication")
    });
    window.click_banner("log-in");
    wait_for_code_round(&mut window);
    window.type_text(&format!("{CODE}\r"));
    window.wait_until("connected again", |w| w.status().is_none());
    window.run("echo third-$((4*4))", "third-16");
    window.close();
}

#[test]
fn installation_errors_appear_with_their_explanations_on_almalinux_9() {
    // A home mounted noexec: neno-server can't run from it.
    let options = HostOptions {
        podman_args: vec![
            "--tmpfs".to_owned(),
            "/home/neno-test:rw,noexec,size=64m,mode=0700".to_owned(),
        ],
        ..HostOptions::default()
    };
    let Some(fixture) = Fixture::start(&options) else {
        return;
    };
    fixture.sh("root", &format!("chown {TEST_USER}: /home/{TEST_USER}"));
    fixture.authorize_new_key("id_lab", "");
    fixture.write_config("    IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n");
    let mut window = fixture.open();
    window.wait_for_dialog("Trust the host key of lab?");
    window.press_button("Trust and connect");
    window.wait_until("the failure", |w| w.status() == Some("failed"));
    // The notice wraps long lines.
    let shown = window.shown().replace('\n', "");
    assert!(
        shown.contains("Could not connect to lab")
            && shown.contains("/home/neno-test is mounted noexec"),
        "{shown}"
    );
    assert!(
        window.host_window().ui().banners()[0]
            .text
            .contains("mounted noexec")
    );
    window.close();
}

#[test]
fn a_noisy_login_script_is_explained_on_almalinux_9() {
    let Some(fixture) = Fixture::start(&HostOptions::default()) else {
        return;
    };
    fixture.authorize_new_key("id_lab", "");
    fixture.write_config("    IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n");
    fixture.sh(TEST_USER, "echo 'echo Welcome to the lab' >> ~/.bashrc");
    let mut window = fixture.open();
    window.wait_for_dialog("Trust the host key of lab?");
    window.press_button("Trust and connect");
    window.wait_until("the failure", |w| w.status() == Some("failed"));
    let shown = window.shown().replace('\n', "");
    assert!(
        shown.contains("the login scripts on this Host print text"),
        "{shown}"
    );
    window.close();
}

/// A desktop without a display, for the whole app.
#[derive(Default)]
struct Desk {
    windows: std::collections::BTreeMap<u64, Headless>,
    next: u64,
}

impl Desktop for Desk {
    fn open_window(&mut self, _options: &WindowOptions) -> Result<WindowId, String> {
        self.next += 1;
        self.windows.insert(self.next, Headless::new(1400, 560));
        Ok(WindowId::from_raw(self.next))
    }

    fn window(&mut self, id: WindowId) -> Option<&mut dyn Surface> {
        (self.windows.get_mut(&id.into_raw())).map(|window| window as &mut dyn Surface)
    }

    fn close_window(&mut self, id: WindowId) {
        self.windows.remove(&id.into_raw());
    }

    fn exit(&mut self) {}
}

/// The app with its Windows on `desk`; the test plays the event loop.
struct Desked {
    client: Client,
    desk: Desk,
    wakes: Receiver<()>,
}

impl Desked {
    fn start(connector: Connector, ssh_config: SshConfig, hosts: &[&str]) -> Desked {
        let hosts = hosts.iter().map(|name| ConfigHost::alias(*name)).collect();
        let mut client = Client::new(connector, hosts)
            .with_fonts(Fonts::embedded)
            .with_ssh_config(ssh_config)
            .with_recent_list(neno::app::RecentList::in_memory());
        let (tx, wakes) = channel();
        let mut desk = Desk::default();
        client.start(
            &mut desk,
            Arc::new(move || {
                let _ = tx.send(());
            }),
        );
        Desked {
            client,
            desk,
            wakes,
        }
    }

    fn event(&mut self, id: WindowId, event: Event) {
        self.client.window_event(&mut self.desk, id, event);
    }

    fn type_text(&mut self, id: WindowId, text: &str) {
        for key in typing(text) {
            self.event(id, Event::Key(key));
        }
    }

    fn dialog(&self, id: WindowId) -> Option<String> {
        let dialog = self.client.window(id)?.ui().dialog()?;
        Some(dialog.title().to_owned())
    }

    fn wait_until(&mut self, what: &str, check: impl Fn(&Desked) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !check(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            if self.wakes.recv_timeout(Duration::from_millis(50)).is_ok() {
                while self.wakes.try_recv().is_ok() {}
                self.client.wake_up(&mut self.desk);
            }
        }
    }

    /// Clicks the button of Window `id`'s banner that retries or logs in
    /// to the Host.
    fn click_retry(&mut self, id: WindowId) {
        let layout = self.client.window_mut(id).unwrap().layout();
        let (x, y) = (layout.banners.iter())
            .find_map(|banner| {
                let rect = banner.rect();
                let y = f64::from(rect.y) + f64::from(rect.height) / 2.0;
                (rect.x..rect.x + rect.width)
                    .rev()
                    .map(f64::from)
                    .find_map(|x| {
                        matches!(
                            banner.hit(x, y),
                            Some(NoticeHit::Action("retry" | "log-in"))
                        )
                        .then_some((x, y))
                    })
            })
            .expect("a banner to retry with");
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
            self.event(
                id,
                Event::Pointer {
                    event,
                    mods: Mods::empty(),
                    scroll: None,
                },
            );
        }
    }

    fn connected(&mut self, id: WindowId) {
        self.wait_until("a shell prompt", |app| {
            app.client
                .window(id)
                .is_some_and(|w| w.shown_text().contains(TEST_USER))
        });
    }
}

#[test]
fn the_login_asks_in_the_window_that_added_the_host_on_almalinux_9() {
    let options = HostOptions {
        sshd_args: vec!["-o".to_owned(), "PasswordAuthentication=yes".to_owned()],
        ..HostOptions::default()
    };
    let Some(fixture) = Fixture::start(&options) else {
        return;
    };
    let password = unique_password();
    fixture.set_password(&password);
    // lab logs in with the password; keyed and keyed2, the same Host under
    // other names, with a key.
    let key = fixture.authorize_new_key("id_keyed", "");
    let port = fixture.host.ssh_addr().port();
    let keyed = |name: &str| {
        format!(
            "Host {name}\n    HostName 127.0.0.1\n    Port {port}\n    User {TEST_USER}\n    \
             IdentityAgent none\n    IdentityFile {}\n{QUICK_SSH}",
            key.display()
        )
    };
    fixture.write_config("    PubkeyAuthentication no\n    PreferredAuthentications password\n");
    let config = fixture.ssh_dir().join("config");
    let lab = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!("{}{}{lab}", keyed("keyed"), keyed("keyed2")),
    )
    .unwrap();
    let Connector::Hosts { ssh_config, .. } = fixture.connector() else {
        unreachable!("over SSH");
    };
    let mut app = Desked::start(fixture.connector(), ssh_config, &["keyed"]);
    let first = app.client.host_window("keyed").expect("keyed's window");

    // Its own Host's key is asked in the Window opened on it.
    app.wait_until("the host key", |app| app.dialog(first).is_some());
    assert_eq!(
        app.dialog(first).as_deref(),
        Some("Trust the host key of keyed?")
    );
    let trust = app
        .client
        .window(first)
        .unwrap()
        .ui()
        .dialog()
        .unwrap()
        .buttons()
        .iter()
        .position(|b| b.label == "Trust and connect")
        .unwrap();
    while app
        .client
        .window(first)
        .unwrap()
        .ui()
        .dialog()
        .unwrap()
        .focus()
        != Some(DialogFocus::Button(trust))
    {
        app.event(first, Event::Key(press(Key::Tab, "", None)));
    }
    app.event(first, Event::Key(press(Key::Enter, "", None)));
    app.connected(first);

    // Another Window, focused last; its Host's key is known already.
    let second = app
        .client
        .request(
            &mut app.desk,
            neno::instance::Opening {
                host: Some("keyed2".to_owned()),
                recipe: None,
                activation_token: None,
            },
        )
        .unwrap();
    app.connected(second);
    app.event(first, Event::Focused(false));
    app.event(second, Event::Focused(true));

    // lab, chosen in the first Window's picker: its password is asked
    // there, not in the Window focused last.
    app.event(first, Event::Key(common::keys::ctrl_shift('h')));
    app.type_text(first, "lab\r");
    app.wait_until("the password", |app| app.dialog(first).is_some());
    assert_eq!(app.dialog(first).as_deref(), Some("Log in to lab"));
    assert_eq!(app.dialog(second), None);

    // The focused Window adds lab too, and shows it: a wrong password is
    // still asked again in the Window that started the Connection.
    app.event(second, Event::Key(common::keys::ctrl_shift('h')));
    app.type_text(second, "lab\r");
    app.wait_until("lab's waiting Tab", |app| {
        app.client.window(second).unwrap().tab_row().len() == 2
    });
    app.type_text(first, "not the password\r");
    app.wait_until("the password asked again", |app| {
        let window = app.client.window(first).unwrap();
        window.ui().dialog().and_then(|d| d.error()) == Some("Wrong password. Try again.")
    });
    assert_eq!(app.dialog(second), None);
    app.type_text(first, &format!("{password}\r"));
    for id in [first, second] {
        app.wait_until("lab's Tab", |app| {
            let row = app.client.window(id).unwrap().tab_row();
            row.len() == 2 && row[1].0 == "lab"
        });
    }
    app.connected(first);
    assert_eq!(app.dialog(second), None);
}

#[test]
fn the_login_asks_where_the_host_is_shown_once_its_asker_let_go_of_it_on_almalinux_9() {
    let options = HostOptions {
        sshd_args: vec!["-o".to_owned(), "PasswordAuthentication=yes".to_owned()],
        ..HostOptions::default()
    };
    let Some(fixture) = Fixture::start(&options) else {
        return;
    };
    let password = unique_password();
    fixture.set_password(&password);
    let key = fixture.authorize_new_key("id_keyed", "");
    let port = fixture.host.ssh_addr().port();
    let keyed = |name: &str| {
        format!(
            "Host {name}\n    HostName 127.0.0.1\n    Port {port}\n    User {TEST_USER}\n    \
             IdentityAgent none\n    IdentityFile {}\n{QUICK_SSH}",
            key.display()
        )
    };
    fixture.write_config("    PubkeyAuthentication no\n    PreferredAuthentications password\n");
    let config = fixture.ssh_dir().join("config");
    let lab = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!("{}{}{lab}", keyed("keyed"), keyed("keyed2")),
    )
    .unwrap();
    // Every Host's key is known: only passwords are asked.
    let known = Command::new("ssh-keyscan")
        .args(["-p", &port.to_string(), "127.0.0.1"])
        .output()
        .expect("ssh-keyscan");
    let neno_known = fixture.neno_known_hosts();
    std::fs::create_dir_all(neno_known.parent().unwrap()).unwrap();
    std::fs::write(&neno_known, known.stdout).unwrap();
    let Connector::Hosts { ssh_config, .. } = fixture.connector() else {
        unreachable!("over SSH");
    };
    let mut app = Desked::start(fixture.connector(), ssh_config, &["keyed", "keyed2"]);
    let first = app.client.host_window("keyed").expect("keyed's window");
    let second = app.client.host_window("keyed2").expect("keyed2's window");
    app.connected(first);
    app.connected(second);

    // The first Window adds lab; its login is declined there.
    app.event(first, Event::Key(common::keys::ctrl_shift('h')));
    app.type_text(first, "lab\r");
    app.wait_until("the password", |app| app.dialog(first).is_some());
    app.event(first, Event::Key(press(Key::Escape, "", None)));
    app.wait_until("lab's banner", |app| {
        let window = app.client.window(first).unwrap();
        window.ui().dialog().is_none() && window.ui().banners().len() == 1
    });
    // The second Window adds lab too; then the first lets go of it, and
    // is the Window focused last.
    app.event(second, Event::Key(common::keys::ctrl_shift('h')));
    app.type_text(second, "lab\r");
    app.wait_until("lab's waiting Tab", |app| {
        app.client.window(second).unwrap().tab_row().len() == 2
    });
    app.event(first, Event::Key(common::keys::ctrl_shift('w')));
    assert_eq!(app.client.window(first).unwrap().tab_row().len(), 1);
    app.event(second, Event::Focused(true));
    app.event(second, Event::Focused(false));
    app.event(first, Event::Focused(true));

    // Logging in again asks in the Window that shows lab.
    app.click_retry(second);
    app.wait_until("the password", |app| app.dialog(second).is_some());
    assert_eq!(app.dialog(second).as_deref(), Some("Log in to lab"));
    assert_eq!(app.dialog(first), None);
    app.type_text(second, &format!("{password}\r"));
    app.wait_until("lab's Tab", |app| {
        let row = app.client.window(second).unwrap().tab_row();
        row.len() == 2 && row[1].0 == "lab"
    });
    app.connected(second);
}
