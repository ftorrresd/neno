//! Opening Recipes from the app (Tabs only, no
//! commands run), on a desktop without a display (Seam 2: what the
//! windows show and do, from their keys, the palette and `neno --recipe`
//! requests), against Hosts on this computer: `neno-server bridge` started
//! directly, without SSH. Every Host of a test is the same local Host,
//! reached through a window of its own.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::keys::{ctrl_shift, press, typing};
use common::local::{LocalHost, server_bin};
use common::window::Window;
use neno::app::{
    AppConfig, Client, Connector, Desktop, RecentList, RecipeApprovals, Surface, WindowRequest,
};
use neno::instance::Opening;
use neno_client_core::bridge::{AttachOptions, Bridge, BridgeOptions, ClientIdentity, Launcher};
use neno_client_core::config::{Host, LOCAL_HOST, LiveConfig};
use neno_client_core::workspace::Workspace;
use neno_platform::{Event, WindowId, WindowOptions};
use neno_render::ui::DialogFocus;
use neno_render::ui::{NoticeHit, PointerButton, PointerEvent};
use neno_render::{Damage, Fonts, Frame};
use neno_vt::{Key, KeyEvent, Mods};

const TIMEOUT: Duration = Duration::from_secs(20);

/// A window without a display.
struct Headless {
    size: (u32, u32),
    redraw: bool,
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

    fn present(&mut self, _: &Frame, _: &Damage) -> Result<(), String> {
        Ok(())
    }

    fn set_title(&mut self, _: &str) {}

    fn focus(&mut self) {
        self.focused += 1;
    }
}

/// A desktop without a display.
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
                redraw: true,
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

/// The app on a desktop without a display, its Hosts on this computer.
/// While the file `slow` exists in its home, bridges wait before they
/// start (the Host is still being reached); while `down` exists, they
/// fail (the Host is unreachable).
struct App {
    client: Client,
    desktop: Headlesses,
    wakes: Receiver<()>,
    host: LocalHost,
    home: tempfile::TempDir,
}

impl App {
    fn start(hosts: &[&str], config: &str) -> App {
        App::start_with(hosts, config, |client| client)
    }

    fn start_with(hosts: &[&str], config: &str, setup: impl FnOnce(Client) -> Client) -> App {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("config.toml"), config).unwrap();
        let host = LocalHost::new();
        let script = home.path().join("bridge.sh");
        let dir = home.path().display().to_string();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 if [ -e '{dir}/down' ]; then echo 'no route to the Host' >&2; exit 1; fi\n\
                 while [ -e '{dir}/slow' ]; do sleep 0.05; done\n\
                 exec '{}' \"$@\"\n",
                server_bin().display()
            ),
        )
        .unwrap();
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
        App::launch(host, home, connector, hosts, setup)
    }

    /// The app connecting like `neno` does ([`LocalHost::connector`]): the
    /// Local Host, `local`, is the sandbox reached without SSH.
    fn start_like_neno(config: &str, setup: impl FnOnce(Client) -> Client) -> App {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("config.toml"), config).unwrap();
        let host = LocalHost::new();
        let connector = host.connector(TIMEOUT);
        App::launch(host, home, connector, &[], setup)
    }

    /// Starts the app with the config file in `home`, reaching its Hosts
    /// through `connector`.
    fn launch(
        host: LocalHost,
        home: tempfile::TempDir,
        connector: Connector,
        hosts: &[&str],
        setup: impl FnOnce(Client) -> Client,
    ) -> App {
        let config_path = home.path().join("config.toml");
        let live = LiveConfig::load_with_ssh_config(&config_path, None);
        assert!(live.problem().is_none(), "{:?}", live.problem());
        let hosts: Vec<Host> = hosts
            .iter()
            .map(|name| live.config().host(name).cloned().unwrap())
            .collect();
        let client = Client::new(connector, hosts)
            .with_fonts(Fonts::embedded)
            .with_config(AppConfig::new(live))
            .with_recent_list(RecentList::in_memory())
            .with_recipe_approvals(RecipeApprovals::load(home.path().join("workspace.json")))
            // Started as `neno --new-window`: the Local Host's window would
            // share these Hosts' sandbox.
            .with_host_picker();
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
            home,
        };
        app.draw();
        app
    }

    fn mark(&self, name: &str, on: bool) {
        let path: PathBuf = self.home.path().join(name);
        if on {
            std::fs::write(path, "").unwrap();
        } else {
            let _ = std::fs::remove_file(path);
        }
    }

    fn save_config(&self, text: &str) {
        std::fs::write(self.home.path().join("config.toml"), text).unwrap();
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

    fn window(&self, host: &str) -> WindowId {
        self.client
            .host_window(host)
            .unwrap_or_else(|| panic!("{host}'s window"))
    }

    /// The labels of `host`'s Tabs, left to right.
    fn tabs(&self, host: &str) -> Vec<String> {
        let Some(connection) = self
            .client
            .host_window(host)
            .and_then(|id| self.client.window(id))
        else {
            return Vec::new();
        };
        let bar = connection.ui().title_bar();
        bar.tabs().iter().map(|tab| tab.title.clone()).collect()
    }

    /// The label of `host`'s active Tab.
    fn active(&self, host: &str) -> Option<String> {
        let connection = self.client.window(self.window(host))?;
        let bar = connection.ui().title_bar();
        let active = bar.active()?;
        bar.tabs()
            .iter()
            .find(|tab| tab.id == active)
            .map(|tab| tab.title.clone())
    }

    fn shown(&self, host: &str) -> String {
        self.client
            .window(self.window(host))
            .map(|c| c.shown_text())
            .unwrap_or_default()
    }

    fn wait_for_prompt(&mut self, host: &str) {
        self.wait_until("the prompt", |app| {
            app.shown(host).lines().rev().find(|line| !line.is_empty()) == Some("$")
        });
    }

    fn focused(&self, host: &str) -> u32 {
        self.desktop.windows[&self.window(host).into_raw()].focused
    }

    /// The Host's Sessions, as `name (recipe/tab)`, sorted.
    fn sessions(&self) -> Vec<String> {
        let mut sessions: Vec<String> = self
            .host
            .sessions()
            .iter()
            .map(|s| {
                let name = s["name"].as_str().unwrap_or("-");
                match s["recipe"].as_object() {
                    Some(link) => format!(
                        "{name} ({}/{})",
                        link["name"].as_str().unwrap(),
                        link["tab"].as_str().unwrap()
                    ),
                    None => name.to_owned(),
                }
            })
            .collect();
        sessions.sort();
        sessions
    }

    /// Clicks the action `action` of the first banner of `host`'s window.
    fn click_banner_action(&mut self, host: &str, action: &'static str) {
        let id = self.window(host);
        let layout = self.client.window_mut(id).unwrap().layout();
        let banner = layout.banners.first().expect("a banner");
        let rect = banner.rect();
        let y = f64::from(rect.y) + f64::from(rect.height) / 2.0;
        let x = (rect.x..rect.x + rect.width)
            .map(f64::from)
            .find(|&x| banner.hit(x, y) == Some(NoticeHit::Action(action)))
            .unwrap_or_else(|| panic!("no {action} action on {host}'s banner"));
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

    /// The Recipe whose approval `host`'s window asks for.
    fn asked(&self, host: &str) -> Option<String> {
        let connection = self.client.window(self.client.host_window(host)?)?;
        connection.approval_asked().map(str::to_owned)
    }

    /// Waits for `host`'s window to ask for a Recipe's approval, and
    /// presses the dialog's button `label`.
    fn answer(&mut self, host: &str, label: &str) {
        self.wait_until("the approval dialog", |app| app.asked(host).is_some());
        self.press_button(host, label);
    }

    /// Presses the button `label` of the dialog `host`'s window shows.
    fn press_button(&mut self, host: &str, label: &str) {
        let id = self.window(host);
        let index = self
            .client
            .window(id)
            .unwrap()
            .ui()
            .dialog()
            .expect("a dialog")
            .buttons()
            .iter()
            .position(|b| b.label == label)
            .unwrap_or_else(|| panic!("no button {label:?}"));
        for _ in 0..10 {
            let dialog = self.client.window(id).unwrap().ui().dialog().unwrap();
            if dialog.focus() == Some(DialogFocus::Button(index)) {
                break;
            }
            self.key(id, Key::Tab);
        }
        self.key(id, Key::Enter);
    }

    /// The approvals in the Workspace state file.
    fn approvals(&self) -> Vec<(String, String)> {
        let path = self.home.path().join("workspace.json");
        match Workspace::load(&path) {
            Ok(workspace) => workspace
                .recipe_approvals
                .into_iter()
                .map(|a| (a.recipe, a.hash))
                .collect(),
            Err(error) => panic!("{error}"),
        }
    }

    fn request(&mut self, opening: Opening) -> Option<WindowId> {
        let id = self.client.request(&mut self.desktop, opening);
        self.draw();
        id
    }
}

fn recipe(name: &str) -> Opening {
    Opening {
        host: None,
        recipe: Some(name.to_owned()),
        activation_token: Some("token".to_owned()),
    }
}

fn host(name: &str) -> Opening {
    Opening {
        host: Some(name.to_owned()),
        recipe: None,
        activation_token: None,
    }
}

const CONFIG: &str = r#"
[hosts.web]
address = "web.example"

[hosts.lab]

[recipes.work]
host = "web"

[[recipes.work.tabs]]
name = "dev"
commands = ["echo never-typed"]

[[recipes.work.tabs]]
name = "db"
host = "lab"
focus = true

[[recipes.work.tabs]]
name = "logs"

[recipes.solo]
host = "lab"

[[recipes.solo.tabs]]
name = "notes"
"#;

#[test]
fn neno_recipe_opens_a_window_per_host_with_its_tabs_in_order() {
    let mut app = App::start_with(&[], CONFIG, |client| client.with_recipe("work"));

    assert!(app.client.picker_window().is_none(), "no host picker");
    assert_eq!(app.client.windows().count(), 2);
    let (web, lab) = (app.window("web"), app.window("lab"));
    // "dev" has a command: opening it without.
    app.answer("web", "Open without running");
    app.wait_until("the Tabs", |app| {
        app.tabs("web") == ["dev", "logs"] && app.tabs("lab") == ["db"]
    });
    // The first Tab on a Host without the marked one; the marked one,
    // whose window opened last, so it is in front.
    assert_eq!(app.active("web").as_deref(), Some("dev"));
    assert_eq!(app.active("lab").as_deref(), Some("db"));
    assert!(
        web.into_raw() < lab.into_raw(),
        "the marked Tab's window last"
    );
    assert!(app.focused("lab") > 0);
    assert_eq!(app.desktop.opened.len(), 2);
    assert_eq!(app.desktop.opened[0].activation_token, None);
    app.wait_for_prompt("lab");
    // A Session per Tab, linked to it, and nothing else: the windows
    // opened no Session of their own, and no command ran.
    assert_eq!(
        app.sessions(),
        ["db (work/db)", "dev (work/dev)", "logs (work/logs)"]
    );
    app.wait_for_prompt("web");
    app.key(web, Key::Enter);
    app.pump_for(Duration::from_millis(300));
    assert!(!app.shown("web").contains("never-typed"));
}

#[test]
fn a_recipe_tab_on_local_opens_on_the_local_host() {
    let config = format!(
        "[recipes.notes]\nhost = \"{LOCAL_HOST}\"\n\n\
         [[recipes.notes.tabs]]\nname = \"edit\"\n\n\
         [[recipes.notes.tabs]]\nname = \"build\"\nfocus = true\n"
    );
    let mut app = App::start_like_neno(&config, |client| client.with_recipe("notes"));

    assert_eq!(app.client.windows().count(), 1);
    app.wait_until("the Tabs", |app| app.tabs(LOCAL_HOST) == ["edit", "build"]);
    app.wait_for_prompt(LOCAL_HOST);
    // On this computer, through the Release installed in its releases
    // directory: there is no other way to reach the sandbox.
    assert_eq!(app.sessions(), ["build (notes/build)", "edit (notes/edit)"]);
    let release = app.host.release();
    let installed = app
        .host
        .data_home
        .join("neno/releases")
        .join(release.release_id())
        .join("neno-server");
    assert!(installed.is_file());
}

#[test]
fn a_recipe_reaches_the_running_neno_and_adds_its_tabs_after_the_open_ones() {
    let mut app = App::start(&["web"], CONFIG);
    app.wait_for_prompt("web");
    assert_eq!(app.tabs("web"), ["Session"]);

    // `neno --recipe work` from another process.
    let focused = app.request(recipe("work"));

    assert_eq!(focused, Some(app.window("lab")));
    app.answer("web", "Open without running");
    app.wait_until("the Tabs", |app| {
        app.tabs("web") == ["Session", "dev", "logs"] && app.tabs("lab") == ["db"]
    });
    assert_eq!(app.active("web").as_deref(), Some("dev"));
    assert_eq!(app.focused("web"), 1, "web's window came forward");
    assert_eq!(
        app.desktop.opened[1].activation_token.as_deref(),
        Some("token"),
        "the window of the Tab to focus gets the user's activation"
    );
}

#[test]
fn opening_a_recipe_again_duplicates_nothing_and_attaches_its_detached_sessions() {
    let mut app = App::start(&[], CONFIG);
    app.request(recipe("work"));
    app.answer("web", "Open without running");
    app.wait_until("the Tabs", |app| {
        app.tabs("web") == ["dev", "logs"] && app.tabs("lab") == ["db"]
    });
    let web = app.window("web");
    // Close "dev", the one shown: its Session is detached.
    assert_eq!(app.active("web").as_deref(), Some("dev"));
    app.event(web, Event::Key(ctrl_shift('w')));
    app.wait_until("dev's Tab closed", |app| app.tabs("web") == ["logs"]);
    let sessions = app.sessions().len();

    app.request(recipe("work"));

    app.wait_until("dev again", |app| app.tabs("web") == ["logs", "dev"]);
    app.pump_for(Duration::from_millis(300));
    assert_eq!(app.tabs("web"), ["logs", "dev"], "logs isn't opened twice");
    assert_eq!(app.tabs("lab"), ["db"]);
    assert_eq!(app.active("web").as_deref(), Some("dev"));
    assert_eq!(app.sessions().len(), sessions, "no new Session");
}

#[test]
fn a_host_still_connecting_opens_its_tabs_once_it_connects() {
    let mut app = App::start(&[], CONFIG);
    app.mark("slow", true);

    app.request(recipe("solo"));
    let lab = app.window("lab");
    app.pump_for(Duration::from_millis(300));
    assert!(app.shown("lab").contains("Connecting to lab"));
    assert_eq!(app.client.window(lab).unwrap().recipes_waiting(), ["solo"]);
    assert!(app.tabs("lab").is_empty());

    app.mark("slow", false);
    app.wait_until("the Tab", |app| app.tabs("lab") == ["notes"]);
    app.wait_for_prompt("lab");
    assert_eq!(app.sessions(), ["notes (solo/notes)"]);
    assert!(app.client.window(lab).unwrap().recipes_waiting().is_empty());
}

#[test]
fn an_unreachable_host_shows_why_while_the_others_open_and_closing_it_cancels_its_part() {
    let mut app = App::start(&[], CONFIG);
    app.mark("down", true);
    app.request(host("lab"));
    app.wait_until("lab's failure", |app| {
        app.shown("lab").contains("Could not connect to lab")
    });
    app.mark("down", false);

    app.request(recipe("work"));
    app.answer("web", "Open without running");

    app.wait_until("web's Tabs", |app| app.tabs("web") == ["dev", "logs"]);
    let lab = app.window("lab");
    assert!(app.shown("lab").contains("Could not connect to lab"));
    assert_eq!(app.client.window(lab).unwrap().recipes_waiting(), ["work"]);
    app.event(lab, Event::CloseRequested);
    assert_eq!(app.client.host_window("lab"), None);
    app.pump_for(Duration::from_millis(300));
    assert_eq!(app.sessions(), ["dev (work/dev)", "logs (work/logs)"]);
}

#[test]
fn a_host_whose_login_failed_opens_its_tabs_once_it_connects_on_retry() {
    let mut app = App::start(&[], CONFIG);
    app.mark("down", true);
    app.request(host("lab"));
    app.wait_until("lab's failure", |app| {
        app.shown("lab").contains("Could not connect to lab")
    });
    app.request(recipe("solo"));
    app.pump_for(Duration::from_millis(300));
    assert!(app.tabs("lab").is_empty());
    assert!(app.sessions().is_empty());

    app.mark("down", false);
    app.click_banner_action("lab", "retry");

    app.wait_until("the Recipe's Tab", |app| app.tabs("lab") == ["notes"]);
    app.wait_for_prompt("lab");
    assert_eq!(
        app.sessions(),
        ["notes (solo/notes)"],
        "no Session of its own"
    );
    let lab = app.window("lab");
    assert!(app.client.window(lab).unwrap().recipes_waiting().is_empty());
}

#[test]
fn an_unknown_recipe_is_an_error_that_lists_the_recipes() {
    let mut app = App::start(&["lab"], CONFIG);

    let error = app
        .client
        .open_recipe(&mut app.desktop, "nope", None)
        .unwrap_err();

    assert_eq!(
        error,
        "there is no Recipe called nope. The Recipes are: work, solo"
    );
    assert_eq!(app.client.windows().count(), 1);
}

#[test]
fn no_recipe_opens_at_launch() {
    let mut app = App::start(&[], CONFIG);
    app.pump_for(Duration::from_millis(300));

    assert!(app.client.picker_window().is_some(), "the host picker");
    assert_eq!(app.client.windows().count(), 0);
    assert!(app.sessions().is_empty());
}

#[test]
fn the_palette_opens_a_recipe_by_its_name() {
    let mut app = App::start(&["web"], CONFIG);
    let web = app.window("web");
    app.wait_for_prompt("web");

    app.event(web, Event::Key(ctrl_shift('p')));
    app.type_text(web, "solo");
    app.key(web, Key::Enter);

    app.wait_until("lab's Tab", |app| app.tabs("lab") == ["notes"]);
    assert_eq!(app.tabs("web"), ["Session"]);
}

#[test]
fn a_key_bound_to_a_recipe_opens_it() {
    let config = format!("{CONFIG}\n[keys]\n\"recipe.open.solo\" = \"Ctrl+Shift+R\"\n");
    let mut app = App::start(&["web"], &config);
    let web = app.window("web");
    app.wait_for_prompt("web");

    app.event(web, Event::Key(ctrl_shift('r')));

    app.wait_until("lab's Tab", |app| app.tabs("lab") == ["notes"]);
}

#[test]
fn open_recipe_lists_every_recipe_and_opens_the_one_chosen() {
    let mut app = App::start(&["web"], CONFIG);
    let web = app.window("web");
    app.wait_for_prompt("web");

    app.event(web, Event::Key(ctrl_shift('p')));
    app.type_text(web, "open recipe…");
    let picker = app.client.window(web).unwrap().ui().picker().unwrap();
    assert_eq!(picker.items()[0].title, "Open recipe…");
    app.key(web, Key::Enter);
    let rows = |app: &App| -> Vec<String> {
        let picker = app.client.window(web).unwrap().ui().picker().unwrap();
        picker
            .items()
            .iter()
            .map(|item| {
                format!(
                    "{} ({})",
                    item.title,
                    item.detail.clone().unwrap_or_default()
                )
            })
            .collect()
    };
    assert_eq!(rows(&app), ["work (web, lab)", "solo (lab)"]);
    app.type_text(web, "sol");
    assert_eq!(rows(&app), ["solo (lab)"]);
    app.key(web, Key::Enter);

    assert!(app.client.window(web).unwrap().ui().picker().is_none());
    app.wait_until("lab's Tab", |app| app.tabs("lab") == ["notes"]);
}

#[test]
fn recipe_commands_follow_the_config_file() {
    let mut app = App::start(&["web"], CONFIG);
    let web = app.window("web");
    app.wait_for_prompt("web");
    let titles = |app: &mut App| -> Vec<String> {
        app.event(web, Event::Key(ctrl_shift('p')));
        app.type_text(web, "open recipe");
        let picker = app.client.window(web).unwrap().ui().picker().unwrap();
        let titles = picker.items().iter().map(|i| i.title.clone()).collect();
        app.key(web, Key::Escape);
        titles
    };
    assert!(titles(&mut app).contains(&"Open recipe solo".to_owned()));

    app.save_config(&CONFIG.replace("recipes.solo", "recipes.later"));
    let deadline = Instant::now() + TIMEOUT;
    while !titles(&mut app).contains(&"Open recipe later".to_owned()) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the reload"
        );
        app.pump(Duration::from_millis(50));
    }

    let titles = titles(&mut app);
    assert!(
        titles.contains(&"Open recipe later".to_owned()),
        "{titles:?}"
    );
    assert!(
        !titles.contains(&"Open recipe solo".to_owned()),
        "{titles:?}"
    );
}

// One window, as in the palette's tests: the palette's entries and the
// value step, drawn (golden images) ------------------------------------

fn configured_window() -> Window {
    let mut window = Window::open(720, 420);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, CONFIG).unwrap();
    window.configure(&AppConfig::new(LiveConfig::load_with_ssh_config(
        &path, None,
    )));
    window.wait_for_prompt();
    window
}

fn check_golden(window: &Window, name: &str) {
    let (width, height) = window.surface.size;
    let frame = Frame::from_pixels(width, height, window.surface.screen.clone());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    if let Err(error) = neno_render::golden::check(&dir, name, &frame) {
        panic!("{error}");
    }
}

fn enter() -> KeyEvent {
    press(Key::Enter, "\r", None)
}

#[test]
fn the_palettes_recipe_entries_golden() {
    let mut window = configured_window();
    window.key(ctrl_shift('p'));
    window.type_text("recipe");
    check_golden(&window, "palette_recipes");
}

#[test]
fn the_open_recipe_step_golden() {
    let mut window = configured_window();
    window.key(ctrl_shift('p'));
    window.type_text("open recipe…");
    window.key(enter());
    check_golden(&window, "palette_open_recipe_step");

    // Choosing one asks the app to open it.
    window.key(enter());
    assert_eq!(
        window.host_window_mut().take_requests(),
        [WindowRequest::OpenRecipe("work".to_owned())]
    );
}

// Approval of a Recipe's commands -----------------------

/// A Recipe whose Tabs run commands on two Hosts. `{suffix}` goes into the
/// Tab names (new names: new Sessions), `{n}` into what the first command
/// prints, `{dir}` is the second Tab's starting directory.
fn build_config(suffix: &str, n: u32, dir: &str) -> String {
    format!(
        r#"
[hosts.web]
address = "web.example"

[hosts.lab]

[recipes.build]
host = "web"

[[recipes.build.tabs]]
name = "dev{suffix}"
commands = ["echo ran-$((40+{n}))"]

[[recipes.build.tabs]]
name = "db{suffix}"
host = "lab"
directory = "{dir}"
commands = ["echo db-$((1+1))"]
"#
    )
}

/// Saves the config file and waits until the app reads it.
fn reload(app: &mut App, text: &str) {
    app.save_config(text);
    let expected = LiveConfig::load_with_ssh_config(app.home.path().join("config.toml"), None);
    let expected = expected.config().recipe("build").cloned();
    app.wait_until("the reload", |app| {
        app.client.config().and_then(|c| c.recipe("build").cloned()) == expected
    });
}

fn approved_build_hash(app: &App) -> String {
    let approvals = app.approvals();
    assert_eq!(approvals.len(), 1, "{approvals:?}");
    assert_eq!(approvals[0].0, "build");
    approvals[0].1.clone()
}

/// Pumps until `ready`, checking that no window asks meanwhile.
fn wait_without_asking(app: &mut App, what: &str, ready: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !ready(app) {
        for host in ["web", "lab"] {
            assert_eq!(app.asked(host), None, "{host} asked");
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        app.pump(Duration::from_millis(50));
    }
}

#[test]
fn run_opens_the_recipe_with_its_commands_and_remembers_the_approval() {
    let mut app = App::start(&[], &build_config("", 2, "/tmp"));
    app.request(recipe("build"));
    assert!(app.approvals().is_empty());

    app.answer("web", "Run");

    // One answer for the whole Recipe: lab's window doesn't ask (or
    // stops asking).
    app.wait_until("both Tabs", |app| {
        app.tabs("web") == ["dev"] && app.tabs("lab") == ["db"]
    });
    app.wait_until("dev's command", |app| app.shown("web").contains("ran-42"));
    app.wait_until("db's command", |app| app.shown("lab").contains("db-2"));
    assert_eq!(app.asked("web"), None);
    assert_eq!(app.asked("lab"), None);
    let hash = approved_build_hash(&app);
    assert_eq!(hash.len(), 64);
    assert_eq!(app.sessions(), ["db (build/db)", "dev (build/dev)"]);
}

#[test]
fn open_without_running_opens_the_tabs_and_types_nothing() {
    let mut app = App::start(&[], &build_config("", 2, "/tmp"));
    app.request(recipe("build"));

    app.answer("lab", "Open without running");

    app.wait_until("both Tabs", |app| {
        app.tabs("web") == ["dev"] && app.tabs("lab") == ["db"]
    });
    app.wait_for_prompt("web");
    app.wait_for_prompt("lab");
    app.pump_for(Duration::from_millis(500));
    assert!(!app.shown("web").contains("ran-"), "{}", app.shown("web"));
    assert!(!app.shown("lab").contains("db-"));
    assert_eq!(app.asked("web"), None);
    assert!(app.approvals().is_empty(), "nothing approved");
    assert_eq!(app.sessions(), ["db (build/db)", "dev (build/dev)"]);
}

#[test]
fn cancel_opens_nothing() {
    let mut app = App::start(&["web"], &build_config("", 2, "/tmp"));
    app.wait_for_prompt("web");
    app.request(recipe("build"));

    app.answer("web", "Cancel");

    // lab's window, opened for the Recipe, has nothing to show: it goes.
    app.wait_until("lab's window closed", |app| {
        app.client.host_window("lab").is_none()
    });
    app.pump_for(Duration::from_millis(500));
    assert_eq!(app.tabs("web"), ["Session"]);
    assert_eq!(app.asked("web"), None);
    assert!(
        app.client
            .window(app.window("web"))
            .unwrap()
            .recipes_waiting()
            .is_empty()
    );
    assert_eq!(app.sessions(), ["-"], "only the Session that was open");
    assert!(app.approvals().is_empty());
}

#[test]
fn escape_cancels_too() {
    let mut app = App::start(&["web"], &build_config("", 2, "/tmp"));
    app.wait_for_prompt("web");
    app.request(recipe("build"));
    app.wait_until("the approval dialog", |app| app.asked("web").is_some());

    app.key(app.window("web"), Key::Escape);

    app.wait_until("lab's window closed", |app| {
        app.client.host_window("lab").is_none()
    });
    assert_eq!(app.sessions(), ["-"], "only the Session that was open");
}

#[test]
fn approved_content_never_asks_again_and_any_change_asks() {
    let mut app = App::start(&[], &build_config("", 2, "/tmp"));
    app.request(recipe("build"));
    app.answer("web", "Run");
    app.wait_until("dev's command", |app| app.shown("web").contains("ran-42"));
    let first = approved_build_hash(&app);

    // Other Tab names, the same content: new Sessions, which run their
    // commands without asking.
    reload(&mut app, &build_config("2", 2, "/tmp"));
    app.request(recipe("build"));
    wait_without_asking(&mut app, "the renamed Tabs", |app| {
        app.tabs("web") == ["dev", "dev2"] && app.tabs("lab") == ["db", "db2"]
    });
    app.wait_until("dev2's command", |app| app.shown("web").contains("ran-42"));
    assert_eq!(approved_build_hash(&app), first);

    // Another command asks again.
    reload(&mut app, &build_config("3", 3, "/tmp"));
    app.request(recipe("build"));
    app.answer("web", "Run");
    app.wait_until("dev3's command", |app| app.shown("web").contains("ran-43"));
    let second = approved_build_hash(&app);
    assert_ne!(second, first);

    // Another starting directory asks again.
    reload(&mut app, &build_config("4", 3, "/"));
    app.request(recipe("build"));
    app.answer("lab", "Cancel");
    app.pump_for(Duration::from_millis(500));
    assert!(!app.tabs("web").contains(&"dev4".to_owned()));
    assert_eq!(approved_build_hash(&app), second, "nothing new approved");

    // Another Host asks again: the first Tab moves to lab.
    let moved =
        build_config("5", 3, "/").replacen("name = \"dev5\"", "name = \"dev5\"\nhost = \"lab\"", 1);
    reload(&mut app, &moved);
    app.request(recipe("build"));
    app.wait_until("the approval dialog", |app| app.asked("lab").is_some());
}

#[test]
fn an_approval_is_kept_on_this_computer_across_restarts() {
    let first = App::start(&[], &build_config("", 2, "/tmp"));
    let workspace = first.home.path().join("workspace.json");
    let mut first = first;
    first.request(recipe("build"));
    first.answer("web", "Run");
    first.wait_until("dev's command", |app| app.shown("web").contains("ran-42"));

    // Another neno on this computer, on Hosts without the Sessions.
    let path = workspace.clone();
    let mut second = App::start_with(&[], &build_config("", 2, "/tmp"), move |client| {
        client.with_recipe_approvals(RecipeApprovals::load(path))
    });
    second.request(recipe("build"));
    wait_without_asking(&mut second, "the Tabs", |app| {
        app.tabs("web") == ["dev"] && app.tabs("lab") == ["db"]
    });
    second.wait_until("dev's command", |app| app.shown("web").contains("ran-42"));
    drop(first);
}

#[test]
fn reopening_a_recipe_that_creates_no_session_asks_nothing_and_runs_nothing() {
    let mut app = App::start(&[], &build_config("", 2, "/tmp"));
    app.request(recipe("build"));
    app.answer("web", "Open without running");
    app.wait_until("both Tabs", |app| {
        app.tabs("web") == ["dev"] && app.tabs("lab") == ["db"]
    });
    let web = app.window("web");
    app.event(web, Event::Key(ctrl_shift('w')));
    app.wait_until("dev's Tab closed", |app| {
        app.client.host_window("web").is_none()
    });

    app.request(recipe("build"));

    wait_without_asking(&mut app, "dev again", |app| {
        app.client.host_window("web").is_some() && app.tabs("web") == ["dev"]
    });
    app.wait_for_prompt("web");
    app.pump_for(Duration::from_millis(500));
    assert_eq!(app.asked("web"), None);
    assert_eq!(app.asked("lab"), None);
    assert!(!app.shown("web").contains("ran-"));
    assert_eq!(app.sessions(), ["db (build/db)", "dev (build/dev)"]);
}

#[test]
fn the_approval_dialog_golden() {
    let mut window = configured_window();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        r#"
[hosts.web]
address = "web.example"

[hosts.lab]

[recipes.api]
host = "web"

[[recipes.api.tabs]]
name = "server"
directory = "~/src/api"
commands = ["git pull --ff-only", "make run"]

[[recipes.api.tabs]]
name = "db"
host = "lab"
commands = ["psql api"]

[[recipes.api.tabs]]
name = "logs"
"#,
    )
    .unwrap();
    let live = LiveConfig::load_with_ssh_config(&path, None);
    let recipe = Arc::new(live.config().recipe("api").unwrap().clone());
    let plan = neno_client_core::recipes::RecipePlan::new(&recipe);

    window
        .host_window_mut()
        .open_recipe(1, &recipe, plan.host("web").unwrap(), None);
    window.wait_until("the approval dialog", |window| {
        window.host_window().approval_asked() == Some("api")
    });
    window.draw();
    check_golden(&window, "recipe_approval");

    // "Open without running" is what Enter does.
    window.key(enter());
    assert_eq!(window.host_window().approval_asked(), None);
    let requests = window.host_window_mut().take_requests();
    assert_eq!(
        requests,
        [WindowRequest::RecipeAnswered {
            opening: 1,
            answer: neno::app::RecipeAnswer::OpenWithoutRunning,
        }]
    );
    window.wait_until("the Recipe's Tabs", |window| {
        window.host_window().ui().title_bar().tabs().len() == 3
    });
}

// "Run Recipe commands again" (recipes 07).

const RUN_AGAIN: &str = "Run Recipe commands again";

/// The titles the palette of `host`'s window lists for an empty query (it
/// opens the palette and closes it again).
fn palette_titles(app: &mut App, host: &str) -> Vec<String> {
    let id = app.window(host);
    app.event(id, Event::Key(ctrl_shift('p')));
    let titles = app
        .client
        .window(id)
        .unwrap()
        .ui()
        .picker()
        .expect("the palette")
        .items()
        .iter()
        .map(|item| item.title.clone())
        .collect();
    app.key(id, Key::Escape);
    titles
}

/// Runs "Run Recipe commands again" from the palette of `host`'s window.
fn run_again(app: &mut App, host: &str) {
    let id = app.window(host);
    app.event(id, Event::Key(ctrl_shift('p')));
    app.type_text(id, "run recipe commands again");
    let first = app
        .client
        .window(id)
        .unwrap()
        .ui()
        .picker()
        .unwrap()
        .items()[0]
        .title
        .clone();
    assert_eq!(first, RUN_AGAIN);
    app.key(id, Key::Enter);
}

/// The Recipe whose run-again dialog `host`'s window shows.
fn run_again_asked(app: &App, host: &str) -> Option<String> {
    let connection = app.client.window(app.window(host))?;
    connection.run_again_asked().map(str::to_owned)
}

fn banners(app: &App, host: &str) -> Vec<String> {
    app.client
        .window(app.window(host))
        .unwrap()
        .ui()
        .banners()
        .iter()
        .map(|banner| banner.text.clone())
        .collect()
}

fn ctrl_key(key: Key) -> KeyEvent {
    let mut event = press(key, "", None);
    event.mods = Mods::CTRL;
    event
}

/// How often `text` is on `host`'s screen.
fn count(app: &App, host: &str, text: &str) -> usize {
    app.shown(host).matches(text).count()
}

/// web's Tabs of the Recipe `build` opened without running anything, the
/// dev Tab shown, next to a Session of no Recipe.
fn opened_without_running(config: &str) -> App {
    let mut app = App::start(&["web"], config);
    app.wait_for_prompt("web");
    app.request(recipe("build"));
    app.answer("web", "Open without running");
    app.wait_until("the Recipe's Tabs", |app| {
        app.tabs("web") == ["Session", "dev"] && app.tabs("lab") == ["db"]
    });
    assert_eq!(app.active("web").as_deref(), Some("dev"));
    app.wait_for_prompt("web");
    app
}

#[test]
fn run_again_applies_only_in_a_tab_whose_recipe_and_tab_are_still_configured() {
    let mut app = opened_without_running(&build_config("", 2, "/tmp"));
    assert!(palette_titles(&mut app, "web").contains(&RUN_AGAIN.to_owned()));

    // Not in a Tab no Recipe created.
    let web = app.window("web");
    app.event(web, Event::Key(ctrl_key(Key::PageUp)));
    assert_eq!(app.active("web").as_deref(), Some("Session"));
    assert!(!palette_titles(&mut app, "web").contains(&RUN_AGAIN.to_owned()));
    app.event(web, Event::Key(ctrl_key(Key::PageDown)));
    assert_eq!(app.active("web").as_deref(), Some("dev"));
    assert!(palette_titles(&mut app, "web").contains(&RUN_AGAIN.to_owned()));

    // Not once the Recipe's Tab is gone from the config file.
    reload(&mut app, &build_config("2", 2, "/tmp"));
    assert!(!palette_titles(&mut app, "web").contains(&RUN_AGAIN.to_owned()));
    // Nor once the Recipe is.
    let no_recipe = build_config("", 2, "/tmp");
    let no_recipe = &no_recipe[..no_recipe.find("[recipes.build]").unwrap()];
    reload(&mut app, no_recipe);
    assert!(!palette_titles(&mut app, "web").contains(&RUN_AGAIN.to_owned()));
    // It is back with the Recipe.
    reload(&mut app, &build_config("", 2, "/tmp"));
    assert!(palette_titles(&mut app, "web").contains(&RUN_AGAIN.to_owned()));
    // Not once the Recipe's Tab moved to another Host: its commands are
    // meant for that Host now, not this Session.
    let moved =
        build_config("", 2, "/tmp").replacen("name = \"dev\"", "name = \"dev\"\nhost = \"lab\"", 1);
    reload(&mut app, &moved);
    assert!(!palette_titles(&mut app, "web").contains(&RUN_AGAIN.to_owned()));
}

#[test]
fn run_again_needs_control() {
    let mut app = opened_without_running(&build_config("", 2, "/tmp"));
    let dev = app
        .host
        .sessions()
        .into_iter()
        .find(|s| s["recipe"]["tab"] == "dev")
        .expect("dev's Session")["session_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Another computer attaches, which takes Control.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let launcher = app.host.launcher();
    let other = runtime.block_on(async {
        let options = BridgeOptions {
            client: ClientIdentity::new("laptop"),
            request_timeout: TIMEOUT,
            ..BridgeOptions::default()
        };
        let bridge = Bridge::start(launcher, options).await.unwrap();
        let session = bridge
            .attach(
                &dev,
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
    let deadline = Instant::now() + TIMEOUT;
    while palette_titles(&mut app, "web").contains(&RUN_AGAIN.to_owned()) {
        assert!(Instant::now() < deadline, "still offered while read-only");
        app.pump(Duration::from_millis(50));
    }
    drop(other);
}

#[test]
fn run_again_asks_first_and_runs_the_tabs_current_commands() {
    let mut app = opened_without_running(&build_config("", 2, "/tmp"));
    let web = app.window("web");

    // Never approved: it asks, and Cancel runs nothing.
    run_again(&mut app, "web");
    app.wait_until("the run-again dialog", |app| {
        run_again_asked(app, "web").is_some()
    });
    assert_eq!(run_again_asked(&app, "web").as_deref(), Some("build"));
    let dialog = app.client.window(web).unwrap().ui().dialog().unwrap();
    let detail = dialog.detail().unwrap_or_default().to_owned();
    assert!(
        detail.contains("dev on web, in the home directory"),
        "{detail}"
    );
    assert!(detail.contains("$ echo ran-$((40+2))"), "{detail}");
    assert!(detail.contains("db on lab, in /tmp"), "{detail}");
    app.press_button("web", "Cancel");
    assert_eq!(run_again_asked(&app, "web"), None);
    app.pump_for(Duration::from_millis(500));
    assert_eq!(count(&app, "web", "ran-42"), 0);
    assert!(app.approvals().is_empty());

    // Run types them, and remembers the approval.
    run_again(&mut app, "web");
    app.wait_until("the run-again dialog", |app| {
        run_again_asked(app, "web").is_some()
    });
    app.press_button("web", "Run");
    app.wait_until("dev's command", |app| count(app, "web", "ran-42") == 1);
    let first = approved_build_hash(&app);
    // Only in this Tab's Session.
    assert!(!app.shown("lab").contains("db-2"));

    // Approved: running again doesn't ask.
    run_again(&mut app, "web");
    let deadline = Instant::now() + TIMEOUT;
    while count(&app, "web", "ran-42") < 2 {
        assert_eq!(run_again_asked(&app, "web"), None);
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the second run"
        );
        app.pump(Duration::from_millis(50));
    }

    // The Tab's commands as the config file has them now: changed
    // commands ask again.
    reload(&mut app, &build_config("", 3, "/tmp"));
    run_again(&mut app, "web");
    app.wait_until("the run-again dialog", |app| {
        run_again_asked(app, "web").is_some()
    });
    // Enter is Cancel.
    app.key(web, Key::Enter);
    assert_eq!(run_again_asked(&app, "web"), None);
    run_again(&mut app, "web");
    app.wait_until("the run-again dialog", |app| {
        run_again_asked(app, "web").is_some()
    });
    app.press_button("web", "Run");
    app.wait_until("the new command", |app| count(app, "web", "ran-43") == 1);
    assert_ne!(approved_build_hash(&app), first);
}

#[test]
fn a_run_in_progress_is_reported_not_queued() {
    let config = build_config("", 2, "/tmp").replacen(
        r#"commands = ["echo ran-$((40+2))"]"#,
        r#"commands = ["echo ran-$((40+2))", "sleep 600"]"#,
        1,
    );
    let mut app = App::start(&[], &config);
    app.request(recipe("build"));
    app.answer("web", "Run");
    app.wait_until("dev's commands", |app| {
        count(app, "web", "ran-42") == 1 && app.shown("web").contains("sleep 600")
    });

    // Approved, so it doesn't ask; the worker refuses, and the window says
    // why.
    run_again(&mut app, "web");
    app.wait_until("the banner", |app| {
        banners(app, "web")
            .iter()
            .any(|b| b.contains("still running"))
    });
    assert_eq!(run_again_asked(&app, "web"), None);
    app.pump_for(Duration::from_millis(500));
    assert_eq!(count(&app, "web", "ran-42"), 1, "nothing queued");
}
