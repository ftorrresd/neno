//! The Local Host in the config file (ADR 0019): `[hosts.local]`'s
//! settings apply to its window, and Recipes open Tabs on it. Seam 2: the
//! app on a desktop without a display, connecting like `neno` does
//! (`Connector::Hosts`), the Local Host's `neno-server` running in a
//! sandbox on this computer.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::keys::typing;
use common::local::LocalHost;
use neno::app::{AppConfig, Client, Connector, Desktop, Surface};
use neno_client_core::bridge::{BridgeOptions, ClientIdentity};
use neno_client_core::config::LiveConfig;
use neno_client_core::install::InstallOptions;
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{LocalAccount, SshConfig};
use neno_platform::{Clipboard, Event, WindowId, WindowOptions};
use neno_render::{Damage, Fonts, Frame};

const TIMEOUT: Duration = Duration::from_secs(20);

/// A window without a display, keeping its last frame and what it put on
/// the clipboards.
struct Headless {
    size: (u32, u32),
    redraw: bool,
    screen: Vec<u32>,
    clipboards: Vec<(Clipboard, String)>,
}

impl Surface for Headless {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn scale_factor(&self) -> f64 {
        1.0
    }

    fn request_redraw(&mut self) {
        self.redraw = true;
    }

    fn present(&mut self, frame: &Frame, _damage: &Damage) -> Result<(), String> {
        self.screen = frame.pixels().to_vec();
        Ok(())
    }

    fn set_clipboard(&mut self, clipboard: Clipboard, text: String) {
        self.clipboards.push((clipboard, text));
    }
}

/// A desktop without a display.
#[derive(Default)]
struct Headlesses {
    windows: BTreeMap<u64, Headless>,
    next: u64,
}

impl Desktop for Headlesses {
    fn open_window(&mut self, _options: &WindowOptions) -> Result<WindowId, String> {
        self.next += 1;
        self.windows.insert(
            self.next,
            Headless {
                size: (720, 480),
                redraw: true,
                screen: Vec::new(),
                clipboards: Vec::new(),
            },
        );
        Ok(WindowId::from_raw(self.next))
    }

    fn window(&mut self, id: WindowId) -> Option<&mut dyn Surface> {
        self.windows
            .get_mut(&id.into_raw())
            .map(|window| window as &mut dyn Surface)
    }

    fn close_window(&mut self, id: WindowId) {
        self.windows.remove(&id.into_raw());
    }

    fn exit(&mut self) {}
}

/// The app as `neno` starts it, with `ssh_config` as ~/.ssh/config, the
/// config file `config` and an empty Workspace; `setup` adds to the
/// Client.
struct App {
    client: Client,
    desktop: Headlesses,
    wakes: Receiver<()>,
    host: LocalHost,
    _dir: tempfile::TempDir,
}

impl App {
    fn start(ssh_config_text: &str, config: &str, setup: impl FnOnce(Client) -> Client) -> App {
        let host = LocalHost::new();
        let dir = tempfile::tempdir().unwrap();
        let ssh_config = SshConfig {
            path: host.home.join(".ssh/config"),
            local: LocalAccount {
                user: "me".to_owned(),
                home: host.home.clone(),
                uid: 1000,
                host_name: "desk".to_owned(),
            },
            neno_known_hosts: host.home.join(".config/neno/known_hosts"),
        };
        std::fs::create_dir_all(host.home.join(".ssh")).unwrap();
        std::fs::write(&ssh_config.path, ssh_config_text).unwrap();
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, config).unwrap();
        let live = LiveConfig::load_with_ssh_config(&config_path, Some(ssh_config.clone()));
        assert!(live.problem().is_none(), "{:?}", live.problem());
        let connector = Connector::Hosts {
            ssh_config,
            options: Box::new(HostSessionsOptions {
                client: ClientRelease::new(host.release(), OLDEST_SUPPORTED_SERVER).unwrap(),
                install: InstallOptions::default(),
                bridge: BridgeOptions {
                    client: ClientIdentity::new("desk"),
                    request_timeout: TIMEOUT,
                    ..BridgeOptions::default()
                },
                answers: None,
            }),
            local_env: host.env(),
        };
        let client = Client::new(connector, Vec::new())
            .with_fonts(Fonts::embedded)
            .with_config(AppConfig::new(live))
            .with_workspace(dir.path().join("workspace.json"));
        let mut client = setup(client);
        let (tx, wakes) = channel();
        let mut desktop = Headlesses::default();
        client.start(
            &mut desktop,
            Arc::new(move || {
                let _ = tx.send(());
            }),
        );
        let mut app = App {
            client,
            desktop,
            wakes,
            host,
            _dir: dir,
        };
        app.draw();
        app
    }

    fn draw(&mut self) {
        let ids: Vec<u64> = self.desktop.windows.keys().copied().collect();
        for id in ids {
            let redraw = self
                .desktop
                .windows
                .get_mut(&id)
                .is_some_and(|w| std::mem::take(&mut w.redraw));
            if redraw {
                self.client
                    .window_event(&mut self.desktop, WindowId::from_raw(id), Event::Redraw);
            }
        }
    }

    fn pump(&mut self, wait: Duration) {
        if self.wakes.recv_timeout(wait).is_ok() {
            while self.wakes.try_recv().is_ok() {}
            self.client.wake_up(&mut self.desktop);
            self.draw();
        }
    }

    fn wait_until(&mut self, what: &str, check: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !check(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.pump(Duration::from_millis(50));
        }
    }

    fn local_window(&self) -> WindowId {
        self.client
            .host_window("local")
            .expect("a window on the Local Host")
    }

    fn shown(&self) -> String {
        self.client
            .window(self.local_window())
            .map(|window| window.shown_text())
            .unwrap_or_default()
    }

    fn wait_for_tabs(&mut self, count: usize) {
        self.wait_until("the Tabs' Sessions", |app| {
            app.client
                .host_window("local")
                .and_then(|id| app.client.window(id))
                .is_some_and(|window| window.attached_tabs() == count)
        });
    }

    fn wait_for_prompt(&mut self) {
        self.wait_until("the prompt", |app| {
            app.shown().lines().rev().find(|line| !line.is_empty()) == Some("$")
        });
    }

    /// Types `command` and waits until the screen shows `mark`.
    fn run(&mut self, command: &str, mark: &str) {
        let id = self.local_window();
        for key in typing(&format!("{command}\r")) {
            self.client
                .window_event(&mut self.desktop, id, Event::Key(key));
        }
        self.draw();
        self.wait_until(mark, |app| app.shown().contains(mark));
    }

    fn surface(&self) -> &Headless {
        &self.desktop.windows[&self.local_window().into_raw()]
    }
}

/// The installed Release's path under the sandbox, which only the Local
/// Host's path installs into.
fn installed(host: &LocalHost) -> std::path::PathBuf {
    host.data_home
        .join("neno/releases")
        .join(host.release().release_id())
        .join("neno-server")
}

#[test]
fn a_recipe_tab_on_local_opens_on_the_local_host() {
    let config = r#"
[recipes.notes]
host = "local"

[[recipes.notes.tabs]]
name = "edit"

[[recipes.notes.tabs]]
name = "build"
focus = true
"#;
    let mut app = App::start("", config, |client| client.with_recipe("notes"));

    assert_eq!(app.client.window_count(), 1);
    app.wait_for_tabs(2);
    // The Sessions are on this computer, through the Release installed in
    // its releases directory, not over SSH to the `local` alias.
    let mut sessions: Vec<String> = app
        .host
        .sessions()
        .iter()
        .map(|session| {
            let link = &session["recipe"];
            format!(
                "{} ({}/{})",
                session["name"].as_str().unwrap(),
                link["name"].as_str().unwrap(),
                link["tab"].as_str().unwrap()
            )
        })
        .collect();
    sessions.sort();
    assert_eq!(sessions, ["build (notes/build)", "edit (notes/edit)"]);
    assert!(installed(&app.host).is_file());
}

#[test]
fn the_local_hosts_window_takes_its_theme_and_clipboard_writes_from_hosts_local() {
    let config = "theme = \"Tokyo Night\"\n\n\
                  [hosts.local]\n\
                  theme = \"Catppuccin Latte\"\n\
                  clipboard-write = false\n";
    // An alias called `local` that leads nowhere (TEST-NET-1): the Local
    // Host shadows it, and the window says so.
    let ssh_config = "Host local\n    HostName 192.0.2.1\n    ConnectTimeout 1\n";
    let mut app = App::start(ssh_config, config, |client| client);
    app.wait_for_tabs(1);
    app.wait_for_prompt();
    let warning = app
        .client
        .window(app.local_window())
        .unwrap()
        .config_warning();
    assert!(
        warning.is_some_and(|warning| warning.contains("`Host local`")),
        "{warning:?}"
    );

    // Catppuccin Latte's background in the terminal's padding.
    const LATTE_BACKGROUND: u32 = 0xeff1f5;
    let id = app.local_window();
    let area = app.client.window_mut(id).unwrap().layout().terminal;
    app.wait_until("the Local Host's Theme", |app| {
        let surface = app.surface();
        surface
            .screen
            .get((area.y * surface.size.0 + area.x) as usize)
            == Some(&LATTE_BACKGROUND)
    });

    // Programs there can't write the clipboard.
    app.run(
        "printf '\\e]52;c;%s\\a' $(printf 'nope' | base64); echo WRIT''TEN",
        "\nWRITTEN",
    );
    app.pump(Duration::from_millis(300));
    assert!(
        app.surface().clipboards.is_empty(),
        "{:?}",
        app.surface().clipboards
    );
}
