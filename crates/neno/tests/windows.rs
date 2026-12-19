//! Windows holding Tabs of several Hosts, and the host picker, on a
//! desktop without a display (Seam 2: what the app's windows show and do,
//! from their keys and the pointer), against Hosts on this computer:
//! `neno-server bridge` started directly, without SSH.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::keys::{ctrl_shift, press, typing};
use common::local::{LocalHost, server_bin};
use neno::app::{AppConfig, Client, Connector, Desktop, RecentList, Surface};
use neno::instance::Opening;
use neno_client_core::bridge::{BridgeOptions, ClientIdentity, Launcher};
use neno_client_core::config::{CheckContext, Config, Host, LOCAL_HOST, LiveConfig};
use neno_client_core::local;
use neno_client_core::ssh::{LocalAccount, SshConfig};
use neno_platform::{Event, WindowId, WindowOptions};
use neno_render::ui::{PointerButton, PointerEvent};
use neno_render::{Damage, Fonts, Frame};
use neno_vt::Key;

const TIMEOUT: Duration = Duration::from_secs(20);

/// A window without a display.
struct Headless {
    size: (u32, u32),
    title: String,
    redraw: bool,
    frames: u32,
    /// What is on screen.
    screen: Vec<u32>,
    /// How often the app brought it forward.
    focused: u32,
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

    fn present(&mut self, frame: &Frame, damage: &Damage) -> Result<(), String> {
        assert_eq!((frame.width(), frame.height()), self.size);
        // The picker's window draws whole frames.
        if !damage.is_empty() {
            self.frames += 1;
            self.screen = frame.pixels().to_vec();
        }
        Ok(())
    }

    fn set_title(&mut self, title: &str) {
        self.title = title.to_owned();
    }

    fn focus(&mut self) {
        self.focused += 1;
    }
}

/// A desktop without a display: its windows, and whether the app ended.
#[derive(Default)]
struct Headlesses {
    windows: BTreeMap<u64, Headless>,
    opened: Vec<WindowOptions>,
    next: u64,
    exited: bool,
}

impl Desktop for Headlesses {
    fn open_window(&mut self, options: &WindowOptions) -> Result<WindowId, String> {
        self.next += 1;
        self.opened.push(options.clone());
        self.windows.insert(
            self.next,
            Headless {
                size: (900, 560),
                title: options.title.clone(),
                redraw: true,
                frames: 0,
                screen: Vec::new(),
                focused: 0,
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

    fn exit(&mut self) {
        self.exited = true;
    }
}

/// A file in the test's private home.
struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new(config: &str, ssh_config: &str) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let home = Home { dir };
        home.write(".config/neno/config.toml", config);
        home.write(".ssh/config", ssh_config);
        home
    }

    fn path(&self, file: &str) -> PathBuf {
        self.dir.path().join(file)
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.path(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn config_text(&self) -> String {
        std::fs::read_to_string(self.path(".config/neno/config.toml")).unwrap()
    }

    fn ssh_config(&self) -> SshConfig {
        SshConfig {
            path: self.path(".ssh/config"),
            local: LocalAccount {
                user: "me".to_owned(),
                home: self.dir.path().to_owned(),
                uid: 1000,
                host_name: "desk".to_owned(),
            },
            neno_known_hosts: self.path(".config/neno/known_hosts"),
        }
    }
}

/// The app on a desktop without a display, its Hosts on this computer.
struct App {
    client: Client,
    desktop: Headlesses,
    wakes: Receiver<()>,
    host: LocalHost,
    /// Each bridge process the app started (a line each): one control
    /// channel per login, and one per attached Session.
    bridges: PathBuf,
    home: Home,
    /// Clicks so far.
    clicks: u64,
}

impl App {
    /// Starts the app with windows on `hosts` (none: nothing to restore).
    fn start(hosts: &[&str], config: &str, ssh_config: &str) -> App {
        let home = Home::new(config, ssh_config);
        let host = LocalHost::new();
        let bridges = home.path("bridges.log");
        let script = home.path("bridge.sh");
        home.write(
            "bridge.sh",
            &format!(
                "#!/bin/sh\necho started >> '{}'\nexec '{}' \"$@\"\n",
                bridges.display(),
                server_bin().display()
            ),
        );
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let Launcher::Local { env, .. } = host.launcher() else {
            unreachable!("a local Host");
        };
        let connector = Connector::Local {
            launcher: Launcher::Local {
                program: script,
                env,
            },
            options: BridgeOptions {
                client: ClientIdentity::new("desk"),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            },
        };
        let live = LiveConfig::load_with_ssh_config(
            home.path(".config/neno/config.toml"),
            Some(home.ssh_config()),
        );
        let hosts: Vec<Host> = hosts
            .iter()
            .map(|name| {
                live.config()
                    .host(name)
                    .cloned()
                    .unwrap_or_else(|| Host::alias(*name))
            })
            .collect();
        let picker = hosts.is_empty();
        let mut client = Client::new(connector, hosts)
            .with_fonts(Fonts::embedded)
            .with_config(AppConfig::new(live))
            .with_ssh_config(home.ssh_config())
            .with_recent_list(RecentList::in_memory());
        if picker {
            // `neno --new-window`: else neno starts on the Local Host.
            client = client.with_host_picker();
        }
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
            bridges,
            home,
            clicks: 0,
        };
        app.draw();
        app
    }

    /// Hands `event` to window `id`, then draws, as the event loop would.
    fn event(&mut self, id: WindowId, event: Event) {
        self.client.window_event(&mut self.desktop, id, event);
        self.draw();
    }

    fn type_text(&mut self, id: WindowId, text: &str) {
        for key in typing(text) {
            self.event(id, Event::Key(key));
        }
    }

    fn key(&mut self, id: WindowId, key: Key) {
        self.event(id, Event::Key(press(key, "", None)));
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

    /// Waits up to `wait` for a wake, then lets the app handle it.
    fn pump(&mut self, wait: Duration) {
        if self.wakes.recv_timeout(wait).is_ok() {
            while self.wakes.try_recv().is_ok() {}
            self.client.wake_up(&mut self.desktop);
            self.draw();
        }
    }

    fn pump_for(&mut self, time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            self.pump(Duration::from_millis(20));
        }
    }

    fn wait_until(&mut self, what: &str, check: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !check(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.pump(Duration::from_millis(50));
        }
    }

    /// What Host `id`'s window shows.
    fn shown(&self, id: WindowId) -> String {
        self.client
            .window(id)
            .map(|c| c.shown_text())
            .unwrap_or_default()
    }

    fn wait_for_prompt(&mut self, id: WindowId) {
        self.wait_until("the prompt", |app| {
            app.shown(id).lines().rev().find(|line| !line.is_empty()) == Some("$")
        });
    }

    fn picker(&self) -> WindowId {
        self.client.picker_window().expect("the host picker").0
    }

    fn items(&self) -> Vec<String> {
        self.client
            .picker_window()
            .map(|(_, picker)| picker.items())
            .unwrap_or_default()
    }

    fn bridges_started(&self) -> usize {
        std::fs::read_to_string(&self.bridges)
            .unwrap_or_default()
            .lines()
            .count()
    }

    fn surface(&self, id: WindowId) -> &Headless {
        &self.desktop.windows[&id.into_raw()]
    }

    /// The host picker's items over Window `id`.
    fn overlay_items(&self, id: WindowId) -> Vec<String> {
        let window = self.client.window(id).expect("a Window");
        window.host_picker_items().expect("the host picker")
    }

    /// Window `id`'s Tab row: each Host's header and its Tabs' labels, as
    /// `host: tab, tab | host: tab`.
    fn tab_row(&self, id: WindowId) -> String {
        let groups = self.client.window(id).unwrap().tab_row();
        let groups: Vec<String> = groups
            .iter()
            .map(|(header, tabs)| format!("{header}: {}", tabs.join(", ")))
            .collect();
        groups.join(" | ")
    }

    /// Adds a Tab of `host` to Window `id` from its host picker, and
    /// waits for its prompt.
    fn add_host(&mut self, id: WindowId, host: &str) {
        self.event(id, Event::Key(ctrl_shift('h')));
        self.type_text(id, &format!("{host}\r"));
        let header = format!("{host}: ");
        self.wait_until(&format!("{host}'s Tab"), |app| {
            app.tab_row(id).contains(&header)
        });
        self.wait_for_prompt(id);
    }

    /// Shows the Tab `step` places right (negative: left) of the active
    /// one in Window `id` (Ctrl+PageDown, Ctrl+PageUp).
    fn cycle_tabs(&mut self, id: WindowId, step: i32) {
        let key = if step > 0 { Key::PageDown } else { Key::PageUp };
        for _ in 0..step.abs() {
            let mut key = press(key, "", None);
            key.mods = neno_vt::Mods::CTRL;
            self.event(id, Event::Key(key));
        }
    }

    /// The names of the files in every Session's Drops folder.
    fn dropped(&self) -> Vec<String> {
        let machines = self.host.cache_home.join("neno/machines");
        let mut names = Vec::new();
        for machine in std::fs::read_dir(machines).into_iter().flatten().flatten() {
            let drops = machine.path().join("drops");
            for session in std::fs::read_dir(drops).into_iter().flatten().flatten() {
                for file in std::fs::read_dir(session.path())
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    names.push(file.file_name().to_string_lossy().into_owned());
                }
            }
        }
        names
    }

    /// Clicks the part of Window `id`'s title bar that `part` finds.
    fn click_title_bar(
        &mut self,
        id: WindowId,
        part: impl Fn(&neno_render::ui::TitleBarLayout) -> neno_render::Rect,
    ) {
        let layout = self.client.window_mut(id).unwrap().layout().title_bar;
        let rect = part(&layout);
        let (x, y) = (
            f64::from(rect.x + rect.width / 2),
            f64::from(rect.y + rect.height / 2),
        );
        let button = PointerButton::Left;
        // Apart from any earlier click: never a double-click.
        let time = Duration::from_secs(self.clicks * 10);
        self.clicks += 1;
        for event in [
            PointerEvent::Moved { x, y },
            PointerEvent::Pressed { x, y, button, time },
            PointerEvent::Released { x, y, button },
        ] {
            self.event(
                id,
                Event::Pointer {
                    event,
                    mods: neno_vt::Mods::empty(),
                    scroll: None,
                },
            );
        }
    }
}

const CONFIG: &str = "\
# My Hosts.
[hosts.web]
address = \"web.example\" # the front end
port = 2222

[hosts.lab]
";

const SSH_CONFIG: &str = "\
Host db web
    User admin
Host *.corp
    User corp
";

#[test]
fn the_host_picker_lists_the_local_host_then_the_configured_hosts_then_ssh_aliases() {
    let app = App::start(&[], CONFIG, SSH_CONFIG);

    assert_eq!(app.client.window_count(), 1);
    let id = app.picker();
    assert_eq!(app.surface(id).title, "Open a host — neno");
    assert!(app.surface(id).frames > 0, "the picker was drawn");
    // The Local Host goes by this computer's name; `web` is in the config
    // file, so its alias isn't listed twice; patterns aren't Hosts.
    let local = local::display_name();
    assert!(local.ends_with(" (local)"), "{local}");
    assert_eq!(
        app.items(),
        [local.as_str(), "web", "lab", "db", "Add host…"]
    );
    let (_, picker) = app.client.picker_window().unwrap();
    let picker = picker.ui().picker().unwrap();
    assert_eq!(picker.items()[0].group.as_deref(), Some("This computer"));
    assert_eq!(
        picker.items()[1].detail.as_deref(),
        Some("web.example:2222")
    );
    assert_eq!(picker.items()[1].group.as_deref(), Some("Hosts"));
    assert_eq!(picker.items()[3].group.as_deref(), Some("~/.ssh/config"));
}

#[test]
fn the_local_host_chosen_in_the_picker_opens_without_ssh() {
    let mut app = App::start(&[], CONFIG, SSH_CONFIG);
    let id = app.picker();

    app.type_text(id, "local\r");

    assert_eq!(app.client.host_window("local"), Some(id));
    assert_eq!(
        app.surface(id).title,
        format!("{} — neno", local::display_name())
    );
    app.wait_for_prompt(id);
}

#[test]
fn neno_connect_local_opens_the_local_hosts_window_named_after_this_computer() {
    let mut app = App::start(&["local"], CONFIG, SSH_CONFIG);
    let local = app
        .client
        .host_window("local")
        .expect("the Local Host's window");
    assert!(app.client.picker_window().is_none());
    assert_eq!(
        app.surface(local).title,
        format!("{} — neno", local::display_name())
    );
    app.wait_for_prompt(local);
    assert_eq!(app.host.sessions().len(), 1);
    // There is nothing to Update.
    assert!(app.client.window(local).unwrap().ui().banners().is_empty());
}

#[test]
fn typing_filters_the_hosts_and_offers_to_connect_to_what_was_typed() {
    let mut app = App::start(&[], CONFIG, SSH_CONFIG);
    let id = app.picker();

    app.type_text(id, "b");
    assert_eq!(
        app.items(),
        ["web", "lab", "db", "Connect to b", "Add host…"]
    );
    app.type_text(id, "x");
    assert_eq!(app.items(), ["Connect to bx", "Add host…"]);
}

#[test]
fn a_host_chosen_in_the_picker_gets_the_pickers_window() {
    let mut app = App::start(&[], CONFIG, SSH_CONFIG);
    let id = app.picker();

    app.type_text(id, "lab\r");

    assert!(app.client.picker_window().is_none());
    assert_eq!(app.client.host_window("lab"), Some(id));
    assert_eq!(app.client.window(id).unwrap().host().name, "lab");
    assert_eq!(app.surface(id).title, "lab — neno");
    app.wait_for_prompt(id);
    assert_eq!(app.client.window_count(), 1);
}

#[test]
fn opening_a_host_again_focuses_its_window_without_a_second_login() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").expect("lab's window");
    app.wait_for_prompt(lab);
    let bridges = app.bridges_started();
    assert_eq!(bridges, 2, "a login and the first Tab's Session");

    // `neno --connect lab` from another process.
    let again = app.client.request(
        &mut app.desktop,
        Opening {
            host: Some("lab".to_owned()),
            recipe: None,
            activation_token: Some("token".to_owned()),
        },
    );
    assert_eq!(again, Some(lab));
    assert_eq!(app.surface(lab).focused, 1);

    app.pump_for(Duration::from_millis(500));
    assert_eq!(app.bridges_started(), bridges, "no second login");
    assert_eq!(app.host.sessions().len(), 1, "no second Session");
    assert_eq!(app.desktop.opened.len(), 1, "lab's window only");
}

#[test]
fn ctrl_shift_h_opens_the_host_picker_inside_the_window() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(lab);

    app.event(lab, Event::Key(ctrl_shift('h')));

    // No window of its own: an overlay, listing lab as open.
    assert_eq!(app.client.window_count(), 1);
    assert!(app.client.picker_window().is_none());
    let items = app.overlay_items(lab);
    let local = local::display_name();
    assert_eq!(items, [local.as_str(), "web", "lab", "db", "Add host…"]);
    let window = app.client.window(lab).unwrap();
    let picker = window.ui().picker().unwrap();
    assert_eq!(picker.items()[2].detail.as_deref(), Some("open"));

    // Escape closes it, and the terminal has the keys again.
    app.key(lab, Key::Escape);
    assert!(
        app.client
            .window(lab)
            .unwrap()
            .host_picker_items()
            .is_none()
    );
    assert!(app.client.window(lab).unwrap().ui().overlay().is_none());
}

#[test]
fn a_host_chosen_in_the_windows_picker_adds_a_tab_there() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(lab);
    assert_eq!(app.tab_row(lab), "lab: Session");

    app.event(lab, Event::Key(ctrl_shift('h')));
    app.type_text(lab, "db\r");

    // One Window, two Hosts: db's Tab in a group of its own, shown.
    app.wait_until("db's Tab", |app| {
        app.tab_row(lab) == "lab: Session | db: Session"
    });
    assert_eq!(app.client.window_count(), 1);
    assert_eq!(app.desktop.opened.len(), 1);
    assert!(app.client.is_connected_to("db"));
    app.wait_for_prompt(lab);
    assert_eq!(app.surface(lab).title, "db — neno");
    assert_eq!(app.host.sessions().len(), 2);

    // db's "+" adds a Tab to db's group; Ctrl+Shift+T on the first Tab
    // adds one to lab's.
    app.click_title_bar(lab, |layout| layout.groups()[1].new_tab);
    app.wait_until("db's second Tab", |app| {
        app.tab_row(lab) == "lab: Session | db: Session, Session"
    });
    app.event(lab, Event::Key(ctrl_shift('t')));
    app.wait_until("db's third Tab", |app| {
        app.tab_row(lab) == "lab: Session | db: Session, Session, Session"
    });
    // Next Tab from the last goes round to lab's.
    let mut next = press(Key::PageDown, "", None);
    next.mods = neno_vt::Mods::CTRL;
    app.event(lab, Event::Key(next));
    assert_eq!(app.surface(lab).title, "lab — neno");
    app.event(lab, Event::Key(ctrl_shift('t')));
    app.wait_until("lab's second Tab", |app| {
        app.tab_row(lab) == "lab: Session, Session | db: Session, Session, Session"
    });
    app.wait_for_prompt(lab);
    assert_eq!(app.surface(lab).title, "lab — neno");
    assert_eq!(app.host.sessions().len(), 5);
}

#[test]
fn a_hosts_connection_closes_once_no_window_shows_its_tabs() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(lab);
    app.add_host(lab, "db");
    // Another window adds db too: it shares the Connection, no second
    // login.
    let web = open(&mut app, "web");
    app.wait_for_prompt(web);
    let bridges = app.bridges_started();
    app.add_host(web, "db");
    assert_eq!(app.bridges_started(), bridges + 1, "only db's new Session");

    // db's Tab in lab's window closes: web's window still shows db.
    app.event(lab, Event::Key(ctrl_shift('w')));
    assert_eq!(app.tab_row(lab), "lab: Session");
    app.pump_for(Duration::from_millis(300));
    assert!(app.client.is_connected_to("db"));

    // Its last Tab closes: the Connection goes, its Sessions keep
    // running, detached.
    app.event(web, Event::Key(ctrl_shift('w')));
    assert_eq!(app.tab_row(web), "web: Session");
    assert!(!app.client.is_connected_to("db"));
    assert!(app.client.is_connected_to("lab"));
    app.wait_until("db's Sessions detached", |app| {
        let sessions = app.host.sessions();
        sessions.len() == 4 && sessions.iter().filter(|s| s["attachers"] == 0).count() == 2
    });
    assert!(!app.desktop.exited);
}

/// What `neno --connect host` asks of the running neno.
fn open(app: &mut App, host: &str) -> WindowId {
    let opening = Opening {
        host: Some(host.to_owned()),
        recipe: None,
        activation_token: None,
    };
    app.client.request(&mut app.desktop, opening).unwrap()
}

#[test]
fn a_window_lets_go_of_a_host_with_its_last_tab_and_can_take_it_back() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let window = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(window);
    app.add_host(window, "db");

    // lab's only Tab closes: the Window no longer shows lab, and lab's
    // Connection closes. What is per Window follows db now.
    app.cycle_tabs(window, -1);
    app.event(window, Event::Key(ctrl_shift('w')));
    assert_eq!(app.tab_row(window), "db: Session");
    assert!(!app.client.is_connected_to("lab"));
    assert_eq!(app.client.window(window).unwrap().host().name, "db");
    assert_eq!(app.client.host_window("lab"), None);
    let saved = app.client.window(window).unwrap().saved();
    assert_eq!((saved.host.as_str(), saved.tabs.len()), ("db", 1));

    // lab again, on a Connection of its own: its Tab takes Drops.
    app.add_host(window, "lab");
    assert_eq!(app.tab_row(window), "db: Session | lab: Session");
    assert!(app.client.is_connected_to("lab"));
    assert_eq!(app.client.host_window("lab"), Some(window));
    let desk = tempfile::Builder::new()
        .prefix("neno-desk")
        .tempdir_in("/tmp")
        .unwrap();
    let file = desk.path().join("notes.txt");
    std::fs::write(&file, "hello").unwrap();
    app.event(
        window,
        Event::FilesDropped {
            x: 200.0,
            y: 200.0,
            paths: vec![file],
            mods: neno_vt::Mods::empty(),
        },
    );
    app.wait_until("the Drop", |app| app.dropped() == ["notes.txt"]);
    let banners = app.client.window(window).unwrap().ui().banners().to_vec();
    assert!(banners.is_empty(), "{banners:?}");

    // The Workspace keeps the first group's Host's Tabs: db's, then
    // lab's once db's last Tab closed.
    let saved = app.client.window(window).unwrap().saved();
    assert_eq!((saved.host.as_str(), saved.tabs.len()), ("db", 1));
    app.cycle_tabs(window, -1);
    app.event(window, Event::Key(ctrl_shift('w')));
    assert_eq!(app.tab_row(window), "lab: Session");
    let saved = app.client.window(window).unwrap().saved();
    assert_eq!((saved.host.as_str(), saved.tabs.len()), ("lab", 1));
    assert_eq!(app.client.window(window).unwrap().host().name, "lab");
}

#[test]
fn neno_connect_opens_a_window_on_a_host_whose_tabs_all_closed() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let first = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(first);
    app.add_host(first, "db");
    app.cycle_tabs(first, -1);
    app.event(first, Event::Key(ctrl_shift('w')));
    assert_eq!(app.tab_row(first), "db: Session");

    // No Window shows lab: it gets one of its own, with a new Session.
    let lab = open(&mut app, "lab");
    assert_ne!(lab, first);
    app.wait_for_prompt(lab);
    assert_eq!(app.tab_row(lab), "lab: Session");
    assert_eq!(app.client.window_count(), 2);
    // A Window shows db: it comes forward, and nothing opens.
    let focused = app.surface(first).focused;
    assert_eq!(open(&mut app, "db"), first);
    assert_eq!(app.surface(first).focused, focused + 1);
    assert_eq!(app.client.window_count(), 2);
}

#[test]
fn a_connection_stays_open_while_any_window_shows_one_of_its_tabs() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let first = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(first);
    app.add_host(first, "db");
    let web = open(&mut app, "web");
    app.wait_for_prompt(web);
    app.add_host(web, "lab");

    // lab's Tab in the first window closes; web's window still has one.
    app.cycle_tabs(first, -1);
    app.event(first, Event::Key(ctrl_shift('w')));
    assert_eq!(app.tab_row(first), "db: Session");
    app.pump_for(Duration::from_millis(300));
    assert!(app.client.is_connected_to("lab"));
    // The first window holds on to db's Connection only.
    assert_eq!(app.client.window(first).unwrap().host().name, "db");
    assert_eq!(app.client.host_window("lab"), Some(web));
    // Typing in web's lab Tab still reaches lab.
    app.type_text(web, "echo still-$((6*7))\r");
    app.wait_until("lab's output", |app| app.shown(web).contains("still-42"));

    // Closing the first window takes db's Connection, not lab's.
    app.event(first, Event::CloseRequested);
    assert!(!app.client.is_connected_to("db"));
    assert!(app.client.is_connected_to("lab"));
    // web's lab Tab closes: lab's Connection goes.
    app.event(web, Event::Key(ctrl_shift('w')));
    assert!(!app.client.is_connected_to("lab"));
    assert!(app.client.is_connected_to("web"));
}

#[test]
fn two_hosts_in_one_window_golden() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(lab);
    app.event(lab, Event::Key(ctrl_shift('h')));
    app.type_text(lab, "db\r");
    app.wait_until("db's Tab", |app| app.tab_row(lab).contains("db"));
    app.wait_for_prompt(lab);
    app.pump_for(Duration::from_millis(300));
    app.draw();

    check_golden(&app, lab, "two_hosts_in_one_window");
}

#[test]
fn each_host_gets_a_window_of_its_own_in_the_one_process() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();

    let db = app
        .client
        .request(
            &mut app.desktop,
            Opening {
                host: Some("db".to_owned()),
                recipe: None,
                activation_token: Some("token".to_owned()),
            },
        )
        .unwrap();

    assert_ne!(db, lab);
    assert_eq!(app.client.host_window("db"), Some(db));
    assert_eq!(app.client.windows().count(), 2);
    assert_eq!(
        app.desktop.opened[1].activation_token.as_deref(),
        Some("token"),
        "the window opened for the user's action gets focus"
    );
    app.wait_for_prompt(db);
    app.wait_for_prompt(lab);
}

#[test]
fn the_host_picker_is_one_window_that_comes_forward_again() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let neno = Opening {
        host: None,
        recipe: None,
        activation_token: None,
    };

    // `neno` alone from another process.
    let picker = app.client.request(&mut app.desktop, neno.clone()).unwrap();
    let again = app.client.request(&mut app.desktop, neno);

    assert_eq!(again, Some(picker));
    assert_eq!(app.client.window_count(), 2);
    assert_eq!(app.surface(picker).focused, 1);
}

#[test]
fn the_command_palette_opens_the_host_picker_in_the_window() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();

    app.event(lab, Event::Key(ctrl_shift('p')));
    app.type_text(lab, "host picker");
    app.key(lab, Key::Enter);

    assert_eq!(app.client.window_count(), 1);
    assert_eq!(
        app.overlay_items(lab).last().map(String::as_str),
        Some("Add host…")
    );
}

/// Host window `id`'s palette rows of Hosts, as `title (detail)`.
fn palette_hosts(app: &App, id: WindowId) -> Vec<String> {
    let picker = app.client.window(id).unwrap().ui().picker().unwrap();
    picker
        .items()
        .iter()
        .filter(|item| item.group.as_deref() == Some("Hosts"))
        .map(|item| match &item.detail {
            Some(detail) => format!("{} ({detail})", item.title),
            None => item.title.clone(),
        })
        .collect()
}

/// Opens window `id`'s palette, types `query` and runs the Host `host`.
fn palette_choose_host(app: &mut App, id: WindowId, query: &str, host: &str) {
    app.event(id, Event::Key(ctrl_shift('p')));
    app.type_text(id, query);
    loop {
        let picker = app.client.window(id).unwrap().ui().picker().unwrap();
        let selected = &picker.items()[picker.selected().unwrap()];
        if selected.group.as_deref() == Some("Hosts") && selected.title == host {
            break;
        }
        assert!(
            picker.selected().unwrap() + 1 < picker.items().len(),
            "no Host {host} in {:?}",
            palette_hosts(app, id)
        );
        app.key(id, Key::ArrowDown);
    }
    app.key(id, Key::Enter);
}

#[test]
fn the_command_palette_opens_or_focuses_other_hosts_windows() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(lab);

    // The config file's Hosts and ssh_config's aliases, not this window's.
    app.event(lab, Event::Key(ctrl_shift('p')));
    assert_eq!(palette_hosts(&app, lab), ["web (web.example)", "db"]);
    app.key(lab, Key::Escape);

    // An alias: its window opens.
    palette_choose_host(&mut app, lab, "db", "db");
    let db = app.client.host_window("db").expect("db's window");
    assert_ne!(db, lab);
    app.wait_for_prompt(db);

    // A Host found by its address; lab is offered as open.
    app.event(db, Event::Key(ctrl_shift('p')));
    assert_eq!(palette_hosts(&app, db), ["web (web.example)", "lab (open)"]);
    app.key(db, Key::Escape);
    palette_choose_host(&mut app, db, "web.example", "web");
    let web = app.client.host_window("web").expect("web's window");
    assert_eq!(app.client.window_count(), 3);

    // A Host with a window: it comes forward, without a second one.
    palette_choose_host(&mut app, web, "lab", "lab");
    assert_eq!(app.surface(lab).focused, 1);
    assert_eq!(app.client.window_count(), 3);
    assert_eq!(app.desktop.opened.len(), 3);
    app.wait_for_prompt(web);
}

#[test]
fn escape_closes_the_host_picker_and_the_last_window_ends_the_app() {
    let mut app = App::start(&[], CONFIG, SSH_CONFIG);
    let id = app.picker();

    app.key(id, Key::Escape);

    assert_eq!(app.client.window_count(), 0);
    assert!(app.desktop.exited);
}

#[test]
fn the_add_host_form_writes_the_host_into_the_config_file_and_connects() {
    let mut app = App::start(&[], CONFIG, SSH_CONFIG);
    let id = app.picker();
    app.type_text(id, "newbox");
    assert_eq!(app.items(), ["Connect to newbox", "Add host…"]);
    app.key(id, Key::ArrowDown);
    app.key(id, Key::Enter);
    {
        let (_, picker) = app.client.picker_window().unwrap();
        let dialog = picker.ui().dialog().expect("the Add host form");
        assert_eq!(dialog.title(), "Add host");
        let labels: Vec<&str> = dialog.fields().iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["Address", "Port", "User", "Authentication"]);
        assert_eq!(dialog.field_text(0), Some("newbox"));
        assert_eq!(dialog.field_text(3), Some("ssh-agent"));
    }

    app.key(id, Key::Tab);
    app.type_text(id, "2200");
    app.key(id, Key::Tab);
    app.type_text(id, "deploy");
    app.key(id, Key::Enter);

    let text = app.home.config_text();
    assert!(
        text.starts_with(CONFIG),
        "the file as it was, comments and all:\n{text}"
    );
    assert!(
        text.ends_with("[hosts.newbox]\nuser = \"deploy\"\nport = 2200\n"),
        "{text}"
    );
    let config = Config::parse(&text, &CheckContext::default())
        .unwrap()
        .config;
    let host = config.host("newbox").unwrap();
    assert_eq!(
        (host.user.as_deref(), host.port),
        (Some("deploy"), Some(2200))
    );
    // And the picker's window is newbox's now.
    assert_eq!(app.client.host_window("newbox"), Some(id));
    assert_eq!(app.client.window(id).unwrap().host().port, Some(2200));
    app.wait_for_prompt(id);
}

#[test]
fn the_add_host_form_takes_a_key_file_and_says_what_is_wrong() {
    let mut app = App::start(&[], CONFIG, SSH_CONFIG);
    let id = app.picker();
    app.type_text(id, "box2");
    app.key(id, Key::ArrowDown);
    app.key(id, Key::Enter);
    let key_file = app.home.path("id_box2");

    // A bad port.
    app.key(id, Key::Tab);
    app.type_text(id, "99999");
    app.key(id, Key::Enter);
    assert_eq!(
        form_error(&app).as_deref(),
        Some("Port: a number from 1 to 65535")
    );

    // A key file that isn't there.
    for _ in 0..5 {
        app.key(id, Key::Backspace);
    }
    app.key(id, Key::Tab);
    app.key(id, Key::Tab);
    select_all_and_type(&mut app, id, &key_file.display().to_string());
    app.key(id, Key::Enter);
    assert_eq!(
        form_error(&app),
        Some(format!(
            "Authentication: there is no key file at {}",
            key_file.display()
        ))
    );
    assert_eq!(app.home.config_text(), CONFIG, "nothing written yet");

    app.home.write("id_box2", "a key");
    app.key(id, Key::Enter);
    let text = app.home.config_text();
    assert!(
        text.ends_with(&format!(
            "[hosts.box2]\nidentity-file = \"{}\"\n",
            key_file.display()
        )),
        "{text}"
    );
    assert_eq!(app.client.host_window("box2"), Some(id));
}

#[test]
fn the_add_host_form_refuses_the_local_host() {
    // In any case: no Host may be called that.
    for name in [LOCAL_HOST, "Local"] {
        let mut app = App::start(&[], CONFIG, SSH_CONFIG);
        let id = app.picker();
        app.type_text(id, name);
        let add = app
            .items()
            .iter()
            .position(|item| item == "Add host…")
            .expect("Add host…");
        for _ in 0..add {
            app.key(id, Key::ArrowDown);
        }
        app.key(id, Key::Enter);
        app.key(id, Key::Tab);
        app.type_text(id, "22");
        app.key(id, Key::Enter);

        assert_eq!(
            form_error(&app).as_deref(),
            Some("`local` is this computer, the Local Host; it has no SSH settings"),
            "{name}"
        );
        assert_eq!(app.home.config_text(), CONFIG, "nothing written");
        assert_eq!(app.client.window_count(), 1, "only the picker");
    }
}

#[test]
fn cancelling_the_add_host_form_goes_back_to_the_picker() {
    let mut app = App::start(&[], CONFIG, SSH_CONFIG);
    let id = app.picker();
    app.type_text(id, "zz");
    app.key(id, Key::ArrowDown);
    app.key(id, Key::Enter);

    app.key(id, Key::Escape);

    let (_, picker) = app.client.picker_window().unwrap();
    assert!(picker.ui().dialog().is_none());
    assert_eq!(picker.ui().picker().unwrap().query(), "zz");
    assert_eq!(app.home.config_text(), CONFIG);
}

fn form_error(app: &App) -> Option<String> {
    let (_, picker) = app.client.picker_window()?;
    picker.ui().dialog()?.error().map(str::to_owned)
}

/// Replaces the focused field's text.
fn select_all_and_type(app: &mut App, id: WindowId, text: &str) {
    for _ in 0..20 {
        app.key(id, Key::Backspace);
    }
    app.event(id, Event::ImeCommit(text.to_owned()));
}

/// Compares window `id`'s screen with `tests/golden/<name>.png` (`cargo
/// xtask golden --update` rewrites it).
fn check_golden(app: &App, id: WindowId, name: &str) {
    let surface = app.surface(id);
    let (width, height) = surface.size;
    let frame = Frame::from_pixels(width, height, surface.screen.clone());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    if let Err(error) = neno_render::golden::check(&dir, name, &frame) {
        panic!("{error}");
    }
}

#[test]
fn the_host_picker_golden() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(lab);
    app.event(lab, Event::Key(ctrl_shift('h')));
    app.type_text(lab, "b");
    app.draw();

    check_golden(&app, lab, "host_picker");
}

#[test]
fn the_add_host_form_in_a_window_adds_a_tab_of_the_new_host() {
    let mut app = App::start(&["lab"], CONFIG, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    app.wait_for_prompt(lab);
    app.event(lab, Event::Key(ctrl_shift('h')));
    app.type_text(lab, "newbox");
    assert_eq!(app.overlay_items(lab), ["Connect to newbox", "Add host…"]);
    app.key(lab, Key::ArrowDown);
    app.key(lab, Key::Enter);
    let dialog = app
        .client
        .window(lab)
        .unwrap()
        .ui()
        .dialog()
        .expect("the form");
    assert_eq!(dialog.title(), "Add host");
    assert_eq!(dialog.field_text(0), Some("newbox"));

    // Escape goes back to the list, as it was.
    app.key(lab, Key::Escape);
    assert_eq!(app.overlay_items(lab), ["Connect to newbox", "Add host…"]);
    app.key(lab, Key::ArrowDown);
    app.key(lab, Key::Enter);
    app.key(lab, Key::Tab);
    app.type_text(lab, "2200");
    app.key(lab, Key::Enter);

    assert!(
        app.home
            .config_text()
            .ends_with("[hosts.newbox]\nport = 2200\n"),
        "{}",
        app.home.config_text()
    );
    app.wait_until("newbox's Tab", |app| {
        app.tab_row(lab) == "lab: Session | newbox: Session"
    });
    app.wait_for_prompt(lab);
}

#[test]
fn the_add_host_form_golden() {
    let mut app = App::start(&[], CONFIG, SSH_CONFIG);
    let id = app.picker();
    app.type_text(id, "newbox");
    app.key(id, Key::ArrowDown);
    app.key(id, Key::Enter);
    app.key(id, Key::Tab);
    app.type_text(id, "0");
    app.key(id, Key::Enter);

    check_golden(&app, id, "add_host_form");
}

/// The height of neno's own title bar at scale 1.
const TITLE_BAR: usize = 38;

/// A bundled Theme.
fn theme(name: &str) -> &'static neno_theme::Theme {
    neno_theme::bundled_theme(name).unwrap_or_else(|| panic!("{name} is bundled"))
}

/// A colour as the frame holds it: `0x00RRGGBB`.
fn packed(colour: neno_theme::Rgb) -> u32 {
    u32::from(colour.r) << 16 | u32::from(colour.g) << 8 | u32::from(colour.b)
}

impl App {
    /// Whether window `id` is drawn in `theme`: most of its title bar's
    /// top row in the Theme's title bar colour, and most of the terminal
    /// below it in the Theme's background.
    fn drawn_in(&self, id: WindowId, theme: &neno_theme::Theme) -> bool {
        let surface = self.surface(id);
        let width = surface.size.0 as usize;
        if surface.screen.len() < width * (TITLE_BAR + 1) {
            return false;
        }
        let share = |pixels: &[u32], colour: u32| {
            pixels.iter().filter(|&&pixel| pixel == colour).count() * 2 > pixels.len()
        };
        share(&surface.screen[..width], packed(theme.chrome().title_bar))
            && share(
                &surface.screen[TITLE_BAR * width..],
                packed(theme.background()),
            )
    }

    /// Saves the config file, and waits until the app has read it.
    fn save_config(&mut self, text: &str) {
        self.home.write(".config/neno/config.toml", text);
        // The watcher wakes the app; give it time to settle.
        self.pump_for(Duration::from_millis(500));
    }
}

#[test]
fn a_host_with_its_own_theme_draws_its_window_in_it_chrome_included() {
    let config = "[hosts.lab]\ntheme = \"Catppuccin Latte\"\n";
    let mut app = App::start(&["lab", "db"], config, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    let db = app.client.host_window("db").unwrap();
    app.wait_for_prompt(lab);
    app.wait_for_prompt(db);

    assert!(app.drawn_in(lab, theme("Catppuccin Latte")));
    // db has no Theme of its own: the default.
    assert!(app.drawn_in(db, theme("Tokyo Night")));
    assert!(!app.drawn_in(db, theme("Catppuccin Latte")));
}

#[test]
fn a_saved_host_theme_repaints_that_hosts_window_and_no_other() {
    let mut app = App::start(&["lab", "db"], "[hosts.lab]\n", SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    let db = app.client.host_window("db").unwrap();
    app.wait_for_prompt(lab);
    app.wait_for_prompt(db);
    let (tokyo, dracula, nord) = (theme("Tokyo Night"), theme("Dracula"), theme("Nord"));
    assert!(app.drawn_in(lab, tokyo) && app.drawn_in(db, tokyo));

    // db is only an alias in ~/.ssh/config: an entry with just its Theme.
    app.save_config("[hosts.lab]\n\n[hosts.db]\ntheme = \"Dracula\"\n");
    app.wait_until("db in Dracula", |app| app.drawn_in(db, dracula));
    assert!(app.drawn_in(lab, tokyo), "lab keeps the default");

    // A new default reaches the Hosts without a Theme of their own.
    app.save_config("theme = \"Nord\"\n[hosts.lab]\n\n[hosts.db]\ntheme = \"Dracula\"\n");
    app.wait_until("lab in Nord", |app| app.drawn_in(lab, nord));
    assert!(app.drawn_in(db, dracula), "db keeps its own");

    // Without its own Theme again, db takes the default.
    app.save_config("theme = \"Nord\"\n[hosts.lab]\n");
    app.wait_until("db in Nord", |app| app.drawn_in(db, nord));
    // Never reconnected: one Session on the Host per window.
    assert_eq!(app.host.sessions().len(), 2);
}

/// Chooses `theme` in the Theme picker of window `id` and keeps it for
/// this Host (`for_host`) or all Hosts.
fn keep_theme(app: &mut App, id: WindowId, theme: &str, for_host: bool) {
    app.event(id, Event::Key(ctrl_shift('p')));
    app.type_text(id, "theme");
    app.key(id, Key::Enter);
    app.type_text(id, theme);
    app.key(id, Key::Enter);
    let answer = if for_host { "this host" } else { "all hosts" };
    app.type_text(id, answer);
    app.key(id, Key::Enter);
}

#[test]
fn a_theme_kept_for_all_hosts_reaches_every_window_without_its_own_theme() {
    let config = "# Mine\n[hosts.lab] # the lab\n";
    let mut app = App::start(&["lab", "db"], config, SSH_CONFIG);
    let lab = app.client.host_window("lab").unwrap();
    let db = app.client.host_window("db").unwrap();
    app.wait_for_prompt(lab);
    app.wait_for_prompt(db);
    let ssh_config = std::fs::read_to_string(app.home.path(".ssh/config")).unwrap();

    keep_theme(&mut app, lab, "nord", false);
    // The comment above the entry stays with it.
    assert_eq!(
        app.home.config_text(),
        "theme = \"Nord\"\n# Mine\n[hosts.lab] # the lab\n"
    );
    // At once, without waiting for the file watcher.
    let nord = theme("Nord");
    assert!(app.drawn_in(lab, nord));
    assert!(app.drawn_in(db, nord));

    // db is only an alias in ~/.ssh/config: its entry holds just the
    // Theme, and ~/.ssh/config is left alone.
    keep_theme(&mut app, db, "dracula", true);
    assert_eq!(
        app.home.config_text(),
        "theme = \"Nord\"\n# Mine\n[hosts.lab] # the lab\n\n[hosts.db]\ntheme = \"Dracula\"\n"
    );
    assert!(app.drawn_in(db, theme("Dracula")));
    assert!(app.drawn_in(lab, nord));
    assert_eq!(
        std::fs::read_to_string(app.home.path(".ssh/config")).unwrap(),
        ssh_config
    );
    // The watcher's own reload changes nothing.
    app.pump_for(Duration::from_millis(500));
    assert!(app.drawn_in(db, theme("Dracula")) && app.drawn_in(lab, nord));
    assert_eq!(app.host.sessions().len(), 2, "never reconnected");
}
