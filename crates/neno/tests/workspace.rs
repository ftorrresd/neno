//! The Workspace: the Host windows and the Sessions their Tabs
//! show come back when neno starts, and Interrupted Sessions are Recovered
//! only when a Tab attaches them. Seam 2: the app on a desktop without a
//! display, against a Host on this computer (`neno-server bridge` started
//! directly, without SSH).

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::keys::{ctrl_shift, typing};
use common::local::LocalHost;
use neno::app::{Client, Connector, Desktop, RecentList, Surface};
use neno_client_core::bridge::{BridgeOptions, ClientIdentity, Launcher};
use neno_client_core::config::Host;
use neno_client_core::install::InstallOptions;
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{LocalAccount, SshConfig};
use neno_client_core::workspace::{SavedConnection, SavedTab, Workspace};
use neno_commands::{ItemKey, RecentItems};
use neno_platform::{Event, WindowId, WindowOptions};
use neno_render::ui::{NoticeHit, PointerButton, PointerEvent};
use neno_render::{Damage, Fonts, Frame};
use neno_vt::Mods;

const TIMEOUT: Duration = Duration::from_secs(20);

/// A window without a display.
struct Headless {
    size: (u32, u32),
    redraw: bool,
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
        assert_eq!((frame.width(), frame.height()), self.size);
        Ok(())
    }

    fn set_title(&mut self, _title: &str) {}
}

/// A desktop without a display.
#[derive(Default)]
struct Headlesses {
    windows: BTreeMap<u64, Headless>,
    next: u64,
    exited: bool,
}

impl Desktop for Headlesses {
    fn open_window(&mut self, _options: &WindowOptions) -> Result<WindowId, String> {
        self.next += 1;
        self.windows.insert(
            self.next,
            Headless {
                size: (900, 560),
                redraw: true,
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

/// One run of the app: started with `hosts` (none: the Workspace, else
/// the host picker), keeping its Workspace in `file`.
struct App {
    client: Client,
    desktop: Headlesses,
    wakes: Receiver<()>,
}

impl App {
    fn start(host: &LocalHost, file: &Path, hosts: &[&str]) -> App {
        App::start_with(host.launcher(), file, hosts)
    }

    fn start_with(launcher: Launcher, file: &Path, hosts: &[&str]) -> App {
        let connector = Connector::Local {
            launcher,
            options: BridgeOptions {
                client: ClientIdentity::new("desk"),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            },
        };
        App::start_connector(connector, file, hosts)
    }

    fn start_connector(connector: Connector, file: &Path, hosts: &[&str]) -> App {
        let hosts = hosts.iter().map(|name| Host::alias(*name)).collect();
        let mut client = Client::new(connector, hosts)
            .with_fonts(Fonts::embedded)
            .with_workspace(file.to_owned());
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
        };
        app.draw();
        app
    }

    fn event(&mut self, id: WindowId, event: Event) {
        self.client.window_event(&mut self.desktop, id, event);
        self.draw();
    }

    fn type_text(&mut self, id: WindowId, text: &str) {
        for key in typing(text) {
            self.event(id, Event::Key(key));
        }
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

    fn window(&self, host: &str) -> WindowId {
        self.client
            .host_window(host)
            .unwrap_or_else(|| panic!("no window on {host}"))
    }

    fn shown(&self, id: WindowId) -> String {
        self.client
            .window(id)
            .map(|c| c.shown_text())
            .unwrap_or_default()
    }

    /// What the Workspace keeps of `host`'s window now.
    fn saved(&self, host: &str) -> SavedConnection {
        self.client
            .window(self.window(host))
            .expect("a Host window")
            .saved()
    }

    /// The labels of the Tabs in `host`'s title bar.
    fn tab_labels(&self, host: &str) -> Vec<String> {
        let connection = self.client.window(self.window(host)).unwrap();
        connection
            .ui()
            .title_bar()
            .tabs()
            .iter()
            .map(|tab| tab.title.clone())
            .collect()
    }

    fn wait_for_prompt(&mut self, id: WindowId) {
        self.wait_until("the prompt", |app| {
            app.shown(id).lines().rev().find(|line| !line.is_empty()) == Some("$")
        });
    }

    /// Waits until every Tab of `host`'s window shows a Session.
    fn wait_for_tabs(&mut self, host: &str, count: usize) {
        self.wait_until("the Tabs' Sessions", |app| {
            app.client
                .host_window(host)
                .and_then(|id| app.client.window(id))
                .is_some_and(|c| c.attached_tabs() == count)
        });
    }

    /// Clicks the first button of the banner shown first in `id`.
    fn press_banner_button(&mut self, id: WindowId) {
        let layout = self.client.window_mut(id).unwrap().layout();
        let banner = &layout.banners[0];
        let rect = banner.rect();
        let y = f64::from(rect.y) + f64::from(rect.height) / 2.0;
        let x = (rect.x..rect.x + rect.width)
            .map(f64::from)
            .find(|&x| matches!(banner.hit(x, y), Some(NoticeHit::Action(_))))
            .expect("a button");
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

    /// Closes every window and waits for the app to end.
    fn quit(mut self) {
        let ids: Vec<u64> = self.desktop.windows.keys().copied().collect();
        for id in ids {
            self.event(WindowId::from_raw(id), Event::CloseRequested);
        }
        self.wait_until("the app to end", |app| app.desktop.exited);
    }
}

/// A temporary folder for the Workspace state file.
struct State {
    dir: tempfile::TempDir,
}

impl State {
    fn new() -> State {
        State {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join("neno/workspace.json")
    }

    fn workspace(&self) -> Workspace {
        Workspace::load(&self.file()).unwrap()
    }

    fn write(&self, connections: Vec<SavedConnection>) {
        let mut workspace = Workspace::load(&self.file()).unwrap();
        workspace.connections = connections;
        workspace.save(&self.file()).unwrap();
    }
}

fn saved(host: &str, sessions: &[&str], active_tab: usize) -> SavedConnection {
    SavedConnection {
        host: host.to_owned(),
        tabs: sessions
            .iter()
            .map(|session| SavedTab {
                session: (*session).to_owned(),
            })
            .collect(),
        active_tab,
    }
}

fn state_of(host: &LocalHost, id: &str) -> String {
    host.sessions()
        .iter()
        .find(|s| s["session_id"] == id)
        .map(|s| s["state"].as_str().unwrap_or_default().to_owned())
        .unwrap_or_else(|| "gone".to_owned())
}

#[test]
fn the_windows_and_tabs_that_were_open_come_back_when_neno_starts() {
    let host = LocalHost::new();
    let state = State::new();

    let mut first = App::start(&host, &state.file(), &["lab"]);
    let lab = first.window("lab");
    first.wait_for_prompt(lab);
    first.type_text(lab, "echo first-tab\r");
    first.wait_until("the echo", |app| app.shown(lab).contains("\nfirst-tab"));
    first.event(lab, Event::Key(ctrl_shift('t')));
    first.wait_for_tabs("lab", 2);
    first.wait_for_prompt(lab);
    let before = first.saved("lab");
    assert_eq!(before.tabs.len(), 2, "{before:?}");
    assert_eq!(before.active_tab, 1);
    assert_eq!(state.workspace().connections, vec![before.clone()]);
    // Closing the last window quits neno, and keeps it in the Workspace.
    first.quit();
    assert_eq!(state.workspace().connections, vec![before.clone()]);

    let mut second = App::start(&host, &state.file(), &[]);
    assert!(
        second.client.picker_window().is_none(),
        "a Workspace to restore: no host picker"
    );
    let lab = second.window("lab");
    second.wait_for_tabs("lab", 2);
    assert_eq!(
        second.saved("lab"),
        before,
        "the same Sessions, same Tab shown"
    );
    // A Tab opened and closed again leaves the Workspace as it was.
    second.wait_for_prompt(lab);
    second.event(lab, Event::Key(ctrl_shift('t')));
    second.wait_for_tabs("lab", 3);
    second.event(lab, Event::Key(ctrl_shift('w')));
    second.wait_for_tabs("lab", 2);
    assert_eq!(state.workspace().connections, vec![before]);
    second.quit();
}

#[test]
fn closing_a_window_while_another_stays_open_takes_it_out_of_the_workspace() {
    let host = LocalHost::new();
    let state = State::new();
    let mut app = App::start(&host, &state.file(), &["lab", "other"]);
    app.wait_for_tabs("lab", 1);
    app.wait_for_tabs("other", 1);
    let hosts: Vec<String> = state
        .workspace()
        .connections
        .iter()
        .map(|c| c.host.clone())
        .collect();
    assert_eq!(hosts, ["lab", "other"]);
    let other = app.window("other");
    app.event(other, Event::CloseRequested);
    app.wait_until("the window to close", |app| {
        app.client.host_window("other").is_none()
    });
    let hosts: Vec<String> = state
        .workspace()
        .connections
        .iter()
        .map(|c| c.host.clone())
        .collect();
    assert_eq!(hosts, ["lab"]);
    app.quit();
}

/// "Quit neno" (Ctrl+Shift+Q) keeps every window in the Workspace, and
/// they all come back next time.
#[test]
fn quitting_neno_keeps_every_window_in_the_workspace() {
    let host = LocalHost::new();
    let state = State::new();
    let mut app = App::start(&host, &state.file(), &["lab", "other"]);
    app.wait_for_tabs("lab", 1);
    app.wait_for_tabs("other", 1);

    let other = app.window("other");
    app.event(other, Event::Key(ctrl_shift('q')));
    app.wait_until("the app to end", |app| app.desktop.exited);
    let hosts: Vec<String> = state
        .workspace()
        .connections
        .iter()
        .map(|c| c.host.clone())
        .collect();
    assert_eq!(hosts, ["lab", "other"]);
    drop(app);

    let mut app = App::start(&host, &state.file(), &[]);
    app.wait_for_tabs("lab", 1);
    app.wait_for_tabs("other", 1);
    app.quit();
}

#[test]
fn an_interrupted_session_in_a_restored_tab_recovers_when_it_attaches_and_no_other() {
    let host = LocalHost::new();
    let state = State::new();
    let shown = host.create_session("");
    let not_shown = host.create_session("spare");
    host.interrupt(&shown);
    host.interrupt(&not_shown);
    state.write(vec![saved("lab", &[&shown], 0)]);

    let mut app = App::start(&host, &state.file(), &[]);
    let lab = app.window("lab");
    app.wait_for_tabs("lab", 1);
    app.wait_until("the Recovery banner", |app| {
        app.shown(lab).contains("Recovered with a new shell")
    });
    assert!(app.shown(lab).contains("Nothing was run again."));
    assert_eq!(state_of(&host, &shown), "running");
    assert_eq!(
        state_of(&host, &not_shown),
        "interrupted",
        "only what a Tab shows is Recovered"
    );
    assert_eq!(app.saved("lab"), saved("lab", &[&shown], 0));
    app.quit();
    assert_eq!(state_of(&host, &not_shown), "interrupted");
}

#[test]
fn a_tab_whose_session_ended_while_neno_was_closed_is_not_restored() {
    let host = LocalHost::new();
    let state = State::new();
    let kept = host.create_session("kept");
    state.write(vec![saved("lab", &["0123456789abcdef", &kept], 0)]);

    let mut app = App::start(&host, &state.file(), &[]);
    app.wait_for_tabs("lab", 1);
    assert_eq!(app.tab_labels("lab"), ["kept"]);
    assert!(
        app.client
            .window(app.window("lab"))
            .unwrap()
            .ui()
            .banners()
            .is_empty(),
        "an Ended Session is no failure"
    );
    assert_eq!(
        state.workspace().connections,
        vec![saved("lab", &[&kept], 0)]
    );
    app.quit();
}

#[test]
fn a_window_whose_sessions_all_ended_starts_a_new_one() {
    let host = LocalHost::new();
    let state = State::new();
    state.write(vec![saved("lab", &["0123456789abcdef"], 0)]);

    let mut app = App::start(&host, &state.file(), &[]);
    let lab = app.window("lab");
    app.wait_for_tabs("lab", 1);
    app.wait_for_prompt(lab);
    let saved = app.saved("lab");
    assert_eq!(saved.tabs.len(), 1);
    assert_ne!(saved.tabs[0].session, "0123456789abcdef");
    app.quit();
}

#[test]
fn saving_the_workspace_keeps_the_palettes_recent_items() {
    let host = LocalHost::new();
    let state = State::new();
    let mut recent = RecentItems::default();
    recent.record(ItemKey::command("tab.new"));
    let workspace = Workspace {
        recent: recent.clone(),
        ..Workspace::default()
    };
    workspace.save(&state.file()).unwrap();

    let app = {
        let mut app = App::start(&host, &state.file(), &["lab"]);
        app.wait_for_tabs("lab", 1);
        app
    };
    let saved = state.workspace();
    assert_eq!(saved.recent, recent);
    assert_eq!(saved.connections.len(), 1);
    // The palette's list is the same file's.
    assert_eq!(RecentList::load(state.file()).items(), recent);
    app.quit();
}

#[test]
fn with_nothing_to_restore_neno_starts_on_a_local_host_window_that_the_workspace_restores() {
    let host = LocalHost::new();
    let state = State::new();
    let mut app = App::start(&host, &state.file(), &[]);
    assert!(app.client.picker_window().is_none(), "no host picker");
    assert_eq!(app.client.window_count(), 1);
    let local = app.window("local");
    // A new Session there.
    app.wait_for_tabs("local", 1);
    app.wait_for_prompt(local);
    let sessions = host.sessions();
    assert_eq!(sessions.len(), 1);
    let session = sessions[0]["session_id"].as_str().unwrap().to_owned();
    assert_eq!(app.saved("local"), saved("local", &[&session], 0));
    app.quit();

    // The Session outlived neno, and comes back in its Tab.
    let mut app = App::start(&host, &state.file(), &[]);
    app.wait_for_tabs("local", 1);
    assert_eq!(app.saved("local"), saved("local", &[&session], 0));
    assert_eq!(host.sessions().len(), 1, "no second Session");
    app.quit();
}

#[test]
fn an_empty_workspace_starts_on_the_local_host_installed_in_its_releases_directory() {
    let host = LocalHost::new();
    let state = State::new();
    let release = host.release();
    // What `neno` does: the Local Host through local processes of the
    // Client's Release, which it installs; neno's environment is the
    // sandbox's.
    let connector = Connector::Hosts {
        ssh_config: SshConfig {
            path: host.home.join(".ssh/config"),
            local: LocalAccount {
                user: "me".to_owned(),
                home: host.home.clone(),
                uid: 1000,
                host_name: "desk".to_owned(),
            },
            neno_known_hosts: host.home.join(".config/neno/known_hosts"),
        },
        options: Box::new(HostSessionsOptions {
            client: ClientRelease::new(release.clone(), OLDEST_SUPPORTED_SERVER).unwrap(),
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
    let mut app = App::start_connector(connector, &state.file(), &[]);
    let local = app.window("local");
    app.wait_for_tabs("local", 1);
    app.wait_for_prompt(local);

    let installed = host
        .data_home
        .join("neno/releases")
        .join(release.release_id())
        .join("neno-server");
    assert_eq!(
        std::fs::read(&installed).expect("the Release installed"),
        release.binary()
    );
    let sessions = host.sessions();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["release_id"], release.release_id());
    app.quit();
}

#[test]
fn neno_new_window_starts_with_the_host_picker() {
    let host = LocalHost::new();
    let state = State::new();
    let connector = Connector::Local {
        launcher: host.launcher(),
        options: BridgeOptions::default(),
    };
    let mut client = Client::new(connector, Vec::new())
        .with_fonts(Fonts::embedded)
        .with_workspace(state.file())
        .with_host_picker();
    let mut desktop = Headlesses::default();
    client.start(&mut desktop, Arc::new(|| {}));
    assert!(client.picker_window().is_some());
    assert_eq!(client.window_count(), 1);
}

#[test]
fn a_host_that_cannot_be_reached_at_start_keeps_its_tabs_until_it_is() {
    let host = LocalHost::new();
    let state = State::new();
    let session = host.create_session("kept");
    state.write(vec![saved("lab", &[&session], 0)]);
    // The Host can't be reached while `down` exists.
    let down = state.dir.path().join("down");
    std::fs::write(&down, "").unwrap();
    let script = state.dir.path().join("bridge.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n[ -e '{}' ] && exit 1\nexec '{}' \"$@\"\n",
            down.display(),
            common::local::server_bin().display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let Launcher::Local { env, .. } = host.launcher() else {
        unreachable!("a local Host");
    };
    let launcher = Launcher::Local {
        program: script,
        env,
    };

    let mut app = App::start_with(launcher, &state.file(), &[]);
    let lab = app.window("lab");
    app.wait_until("a button to connect again", |app| {
        app.client
            .window(lab)
            .is_some_and(|c| !c.ui().banners().is_empty())
    });
    assert_eq!(app.saved("lab"), saved("lab", &[&session], 0));
    assert_eq!(
        state.workspace().connections,
        vec![saved("lab", &[&session], 0)]
    );

    std::fs::remove_file(&down).unwrap();
    app.press_banner_button(lab);
    app.wait_for_tabs("lab", 1);
    assert_eq!(app.tab_labels("lab"), ["kept"]);
    assert_eq!(app.saved("lab"), saved("lab", &[&session], 0));
    app.quit();
}
