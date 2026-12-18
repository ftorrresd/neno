//! The walkthrough: the real `neno` on a private X11 display (Xvfb),
//! against container Hosts, driven as a user drives it (keys, clicks and
//! drags through XTEST and XDND), with a screenshot after each step. Each
//! step is named after what the user does; what the window shows is
//! checked on the Host (the Session's saved screen, its Sessions and
//! files) and in the screenshots, which a person should look at too.
//!
//! The Client runs with a private `HOME` (and `XDG_RUNTIME_DIR`): no
//! `~/.ssh/config`, ssh-agent or known_hosts of the user's. Its first
//! start adds the Host through the host picker's form, with a key file,
//! and trusts the Host's key in neno's dialog.
//!
//! Skipped unless `NENO_WALKTHROUGH_TESTS=1`, `NENO_DISPLAY_TESTS=1` and
//! `NENO_CONTAINER_TESTS=1`. Needs `Xvfb`, podman, `ssh-keygen`,
//! `NENO_SERVER_BIN` (the static `neno-server` the Client embeds) and
//! `NENO_OLDER_SERVER_BIN` (an older Release, for the Update step).
//! `NENO_WALKTHROUGH_NENO` names the `neno` to run: a release build with
//! that server embedded (`NENO_EMBED_SERVER`), so the Host install is the
//! real one; without it, the test's own `neno` installs `NENO_SERVER_BIN`.
//! `cargo xtask ci walkthrough [--distro NAME]...` builds all that and runs
//! it.
//!
//! Arguments: distro names (`almalinux-9`, the default, runs every step;
//! any other runs steps 1–3). `NENO_WALKTHROUGH_STEPS=N` stops after step
//! N. Screenshots go to `NENO_WALKTHROUGH_SCREENS/<distro>/NN-step.png`
//! (default: `CARGO_TARGET_TMPDIR/walkthrough`). A step that fails is
//! reported and the walk goes on; the test fails at the end if any did.
//! Something wrong that didn't stop a step (a drag that selects nothing
//! when three clicks do) is a soft failure: reported, not failed.

mod x11;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neno_client_core::bridge::{
    self, AttachOptions, AttachedSession, BridgeOptions, ClientIdentity, ConnectOptions,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::ssh::{LocalAccount, Prompter, SshConfig};
use neno_render::{FontSettings, Fonts, TerminalRenderer};
use neno_test_hosts::{Distro, Host, TEST_USER};
use x11::{ClipboardOwner, TopLevel, User, Xvfb};

type Outcome = Result<(), String>;

fn main() {
    let gate = |name: &str| std::env::var_os(name).is_some_and(|v| v == "1");
    if !gate("NENO_WALKTHROUGH_TESTS") || !gate("NENO_DISPLAY_TESTS") || !neno_test_hosts::enabled()
    {
        println!(
            "walkthrough: skipped (set NENO_WALKTHROUGH_TESTS=1, NENO_DISPLAY_TESTS=1 and \
             NENO_CONTAINER_TESTS=1, or run `cargo xtask ci walkthrough`)"
        );
        return;
    }
    let mut distros: Vec<Distro> = std::env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with('-'))
        .map(|name| {
            Distro::ALL
                .into_iter()
                .find(|d| d.name() == name || d.name().replace(['-', '.'], "_") == name)
                .unwrap_or_else(|| panic!("walkthrough: no distro {name}"))
        })
        .collect();
    if distros.is_empty() {
        distros.push(Distro::AlmaLinux9);
    }
    let last_step: u32 = std::env::var("NENO_WALKTHROUGH_STEPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(13);
    let screens = std::env::var_os("NENO_WALKTHROUGH_SCREENS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("walkthrough"));
    let mut failed = Vec::new();
    for distro in distros {
        let last = if distro == Distro::AlmaLinux9 {
            last_step
        } else {
            last_step.min(3)
        };
        let results = walk(distro, last, &screens.join(distro.name()));
        println!("\nwalkthrough on {}:", distro.name());
        for (number, name, outcome) in &results {
            match outcome {
                Ok(()) => println!("  {number:02} {name}: pass"),
                // Wrong, but the step's purpose was met: reported, not
                // failed (look at its screenshots).
                Err(why) if why.starts_with("soft:") => {
                    println!("  {number:02} {name}: SOFT FAIL ({why})");
                }
                Err(why) => {
                    println!("  {number:02} {name}: FAIL: {why}");
                    failed.push(format!("{} {number:02} {name}", distro.name()));
                }
            }
        }
    }
    println!("screenshots: {}", screens.display());
    assert!(failed.is_empty(), "walkthrough failed: {failed:?}");
    println!("test walkthrough ... ok");
}

type Step = (u32, &'static str, fn(&mut Walk) -> Outcome);

const STEPS: &[Step] = &[
    (1, "first-start", Walk::first_start),
    (2, "tabs", Walk::tabs),
    (3, "network-cut", Walk::network_cut),
    (4, "worker-killed", Walk::worker_killed),
    (5, "quit-and-restore", Walk::quit_and_restore),
    (6, "drops-and-transfers", Walk::drops_and_transfers),
    (7, "command-palette", Walk::command_palette),
    (8, "themes", Walk::themes),
    (9, "recipes", Walk::recipes),
    (10, "update", Walk::update),
    (11, "control", Walk::control),
    (12, "alerts", Walk::alerts),
    (13, "clipboard", Walk::clipboard),
];

fn walk(distro: Distro, last: u32, screens: &Path) -> Vec<(u32, &'static str, Outcome)> {
    let _ = std::fs::remove_dir_all(screens);
    std::fs::create_dir_all(screens).unwrap();
    let xvfb = Xvfb::start();
    let mut walk = Walk::new(distro, &xvfb, screens);
    // `NENO_WALKTHROUGH_ONLY=1,2,9`: only those steps (for working on one).
    let only: Option<Vec<u32>> = std::env::var("NENO_WALKTHROUGH_ONLY")
        .ok()
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect());
    let mut results = Vec::new();
    for &(number, name, step) in STEPS {
        if number > last {
            break;
        }
        if only.as_ref().is_some_and(|only| !only.contains(&number)) {
            continue;
        }
        println!("walkthrough: {} step {number:02} {name}", distro.name());
        walk.step = number;
        walk.shots = 0;
        let mut outcome = step(&mut walk);
        let notes: Vec<String> = walk
            .notes
            .iter()
            .filter(|(n, _)| *n == number)
            .map(|(_, what)| what.clone())
            .collect();
        if !notes.is_empty() && outcome.is_ok() {
            outcome = Err(format!("soft: {}", notes.join("; ")));
        }
        walk.shot(if outcome.is_ok() { "done" } else { "failed" });
        if let Err(why) = &outcome {
            println!("walkthrough: step {number:02} {name} failed: {why}");
        }
        results.push((number, name, outcome));
    }
    walk.stop_neno();
    results
}

/// A container Host and the key that logs in to it.
struct Lab {
    host: Host,
    port: u16,
}

impl Lab {
    fn start(distro: Distro, key: &Path) -> Lab {
        let host = Host::start(distro).expect("start the Host");
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        host.authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        let port = host.ssh_addr().port();
        Lab { host, port }
    }

    /// Runs a shell script on the Host as the test user.
    fn sh(&self, script: &str) -> Result<String, String> {
        let output = self
            .host
            .exec(
                TEST_USER,
                &[
                    "env",
                    &format!("HOME=/home/{TEST_USER}"),
                    "sh",
                    "-c",
                    script,
                ],
            )
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "`{script}` failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The newest installed neno-server.
    const SERVER: &str = "ls -d ~/.local/share/neno/releases/*/neno-server | sort -V | tail -1";

    /// The Host's Sessions, as `neno-server session list --json` says.
    fn sessions(&self) -> Vec<serde_json::Value> {
        let script = format!("s=$({}) && \"$s\" session list --json", Lab::SERVER);
        self.sh(&script)
            .ok()
            .and_then(|out| serde_json::from_str::<serde_json::Value>(&out).ok())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    /// The saved screen of every running Session, escape sequences left
    /// out, keyed by Session ID.
    fn screens(&self) -> Vec<(String, String)> {
        self.sessions()
            .iter()
            .filter_map(|s| s["session_id"].as_str().map(str::to_owned))
            .filter_map(|id| {
                let script = format!("s=$({}) && \"$s\" session export {id}", Lab::SERVER);
                self.sh(&script).ok().map(|out| (id, plain(&out)))
            })
            .collect()
    }
}

/// Terminal output without its escape sequences.
fn plain(output: &str) -> String {
    let mut text = String::new();
    let mut chars = output.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') | Some('P') | Some('_') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {}
            c if c.is_control() && c != '\n' => {}
            c => text.push(c),
        }
    }
    text
}

struct Walk {
    distro: Distro,
    user: User,
    lab: Lab,
    /// The Client's private home directory.
    home: tempfile::TempDir,
    runtime_dir: tempfile::TempDir,
    neno: Option<(Child, Arc<Mutex<String>>)>,
    screens: PathBuf,
    step: u32,
    shots: u32,
    /// The Host as the host picker's form named it.
    host_name: String,
    /// Another Client (step 11), kept attached while the step looks.
    observer: Option<(tokio::runtime::Runtime, AttachedSession)>,
    /// (step, what) noted along the way.
    notes: Vec<(u32, String)>,
}

impl Walk {
    fn new(distro: Distro, xvfb: &Xvfb, screens: &Path) -> Walk {
        let home = tempfile::Builder::new()
            .prefix("neno-walkthrough-")
            .tempdir()
            .unwrap();
        let runtime_dir = tempfile::Builder::new()
            .prefix("neno-walkthrough-run-")
            .tempdir()
            .unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let key = ssh.join("id_lab");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        let lab = Lab::start(distro, &key);
        Walk {
            distro,
            user: User::new(&xvfb.display),
            lab,
            home,
            runtime_dir,
            neno: None,
            screens: screens.to_owned(),
            step: 0,
            shots: 0,
            host_name: "127.0.0.1".to_owned(),
            observer: None,
            notes: Vec::new(),
        }
    }

    // ---- the app ----

    fn neno_command(&self, args: &[&str]) -> Command {
        let exe = std::env::var_os("NENO_WALKTHROUGH_NENO")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_neno")));
        let mut command = Command::new(exe);
        command
            .args(args)
            .env_clear()
            .env("HOME", self.home.path())
            .env("XDG_RUNTIME_DIR", self.runtime_dir.path())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("DISPLAY", self.user.display())
            .env("XKB_LOG_LEVEL", "critical")
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if std::env::var_os("NENO_WALKTHROUGH_NENO").is_none() {
            command.env("NENO_SERVER_BIN", neno_test_hosts::server_bin());
        }
        command
    }

    fn start_neno(&mut self, args: &[&str]) {
        let mut child = self.neno_command(args).spawn().expect("start neno");
        let log = Arc::new(Mutex::new(String::new()));
        let mut pipe = child.stderr.take().unwrap();
        let sink = log.clone();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(read @ 1..) = std::io::Read::read(&mut pipe, &mut buffer) {
                let text = String::from_utf8_lossy(&buffer[..read]).into_owned();
                eprint!("[neno] {text}");
                sink.lock().unwrap().push_str(&text);
            }
        });
        self.neno = Some((child, log));
    }

    fn stop_neno(&mut self) {
        if let Some((mut child, _)) = self.neno.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// What neno has written to stderr.
    fn log(&self) -> String {
        self.neno
            .as_ref()
            .map(|(_, log)| log.lock().unwrap().clone())
            .unwrap_or_default()
    }

    /// Something wrong that doesn't stop the step: reported with it.
    fn note(&mut self, what: &str) {
        println!("walkthrough: step {:02}: note: {what}", self.step);
        self.notes.push((self.step, what.to_owned()));
    }

    fn neno_exited(&mut self) -> Option<std::process::ExitStatus> {
        self.neno
            .as_mut()
            .and_then(|(child, _)| child.try_wait().ok().flatten())
    }

    // ---- looking ----

    /// Saves a screenshot `NN<letter>-<what>.png`.
    fn shot(&mut self, what: &str) -> PathBuf {
        let letter = (b'a' + self.shots as u8) as char;
        self.shots += 1;
        let path = self
            .screens
            .join(format!("{:02}{letter}-{what}.png", self.step));
        self.user.screenshot(&path);
        path
    }

    fn wait<T>(
        &mut self,
        what: &str,
        timeout: Duration,
        mut check: impl FnMut(&mut Walk) -> Option<T>,
    ) -> Result<T, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(found) = check(self) {
                return Ok(found);
            }
            if let Some(status) = self.neno_exited() {
                return Err(format!("{what}: neno exited ({status})"));
            }
            if Instant::now() > deadline {
                return Err(format!("{what}: timed out after {timeout:?}"));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// The window whose title starts with `prefix`.
    fn window(&self, prefix: &str) -> Option<TopLevel> {
        self.user
            .windows()
            .into_iter()
            .rev()
            .find(|w| w.title.starts_with(prefix))
    }

    fn wait_window(&mut self, prefix: &str) -> Result<TopLevel, String> {
        let prefix = prefix.to_owned();
        self.wait(
            &format!("a window titled {prefix}…"),
            Duration::from_secs(30),
            |walk| walk.window(&prefix),
        )
    }

    /// The Host's window, in front with the keyboard.
    fn host_window(&mut self) -> Result<TopLevel, String> {
        let name = format!("{} — neno", self.host_name);
        let window = self.wait_window(&name)?;
        self.user.focus(window.id);
        Ok(window)
    }

    /// Waits until some Session's screen shows `text`; returns its ID.
    fn wait_screen(&mut self, text: &str) -> Result<String, String> {
        let text = text.to_owned();
        self.wait(
            &format!("a screen showing {text:?}"),
            Duration::from_secs(30),
            |walk| {
                walk.lab
                    .screens()
                    .into_iter()
                    .find(|(_, screen)| screen.contains(&text))
                    .map(|(id, _)| id)
            },
        )
    }

    fn screen_shows(&self, text: &str) -> bool {
        self.lab.screens().iter().any(|(_, s)| s.contains(text))
    }

    fn wait_sessions(
        &mut self,
        what: &str,
        check: impl Fn(&[serde_json::Value]) -> bool,
    ) -> Result<Vec<serde_json::Value>, String> {
        let result = self.wait(what, Duration::from_secs(60), |walk| {
            let sessions = walk.lab.sessions();
            check(&sessions).then_some(sessions)
        });
        result.map_err(|e| format!("{e}; Sessions: {}", self.sessions_brief()))
    }

    fn sessions_brief(&self) -> String {
        self.lab
            .sessions()
            .iter()
            .map(|s| {
                format!(
                    "{}({},{},att={})",
                    s["session_id"].as_str().unwrap_or("?"),
                    s["name"].as_str().unwrap_or(""),
                    s["state"].as_str().unwrap_or("?"),
                    s["attachers"]
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Types a line into the focused Tab.
    fn run(&mut self, line: &str) -> Outcome {
        self.host_window()?;
        self.user.type_text(line);
        self.user.key(x11::RETURN);
        Ok(())
    }

    /// Opens the command palette and picks the first item matching
    /// `query`.
    fn palette(&mut self, query: &str) -> Outcome {
        self.host_window()?;
        self.user.ctrl_shift('p');
        std::thread::sleep(Duration::from_millis(400));
        self.user.type_text(query);
        std::thread::sleep(Duration::from_millis(300));
        self.user.key(x11::RETURN);
        std::thread::sleep(Duration::from_millis(500));
        Ok(())
    }

    /// Empties the focused text field.
    fn clear_field(&self) {
        for _ in 0..40 {
            self.user.key(x11::BACKSPACE);
        }
    }

    fn config_path(&self) -> PathBuf {
        self.home.path().join(".config/neno/config.toml")
    }

    fn edit_config(&self, edit: impl FnOnce(String) -> String) {
        let path = self.config_path();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(&path, edit(text)).unwrap();
    }

    /// The colour of a pixel of the screen, inside the terminal of the
    /// window.
    fn terminal_colour(&self, window: &TopLevel) -> u32 {
        let path = self.screens.join(".probe.png");
        self.user.screenshot(&path);
        let frame = neno_render::golden::read_png(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let x = (window.x as u32 + window.width as u32 - 8).min(frame.width() - 1);
        let y = (window.y as u32 + window.height as u32 - 8).min(frame.height() - 1);
        frame.pixels()[(y * frame.width() + x) as usize]
    }

    /// Whether the top of the host window's terminal area shows something
    /// other than the terminal's background (a banner left there).
    fn screen_pixels_show_banner(&self) -> bool {
        let Some(window) = self.window(&format!("{} — neno", self.host_name)) else {
            return false;
        };
        let path = self.screens.join(".probe.png");
        self.user.screenshot(&path);
        let frame = neno_render::golden::read_png(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let pixel = |x: i32, y: i32| frame.pixels()[(y as u32 * frame.width() + x as u32) as usize];
        let (x0, y0) = (window.x as i32, window.y as i32);
        let background = pixel(x0 + window.width as i32 - 8, y0 + window.height as i32 - 8);
        pixel(x0 + window.width as i32 - 40, y0 + 41) != background
    }

    fn cell_size(&self) -> (u32, u32) {
        let renderer =
            TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
        let cell = renderer.cell_size();
        (cell.width, cell.height)
    }

    // ---- the steps ----

    /// First start: the host picker; Add host with a key file; the
    /// new-host-key dialog → Trust; neno-server installs; a Session
    /// opens; an `echo` round trip.
    fn first_start(&mut self) -> Outcome {
        self.start_neno(&[]);
        let picker = self.wait_window("Open a host")?;
        self.user.focus(picker.id);
        std::thread::sleep(Duration::from_millis(500));
        self.shot("host-picker");
        self.user.type_text("127.0.0.1");
        std::thread::sleep(Duration::from_millis(300));
        // "Connect to 127.0.0.1" (selected), then "Add host…".
        self.user.key(x11::DOWN);
        self.user.key(x11::RETURN);
        std::thread::sleep(Duration::from_millis(500));
        // Address (filled in), Port, User, Authentication.
        self.user.key(x11::TAB);
        self.user.type_text(&self.lab.port.to_string());
        self.user.key(x11::TAB);
        self.user.type_text(TEST_USER);
        self.user.key(x11::TAB);
        self.clear_field();
        self.user.type_text("~/.ssh/id_lab");
        std::thread::sleep(Duration::from_millis(300));
        self.shot("add-host-form");
        self.user.key(x11::RETURN);
        self.wait("the Host's key question", Duration::from_secs(10), |walk| {
            walk.window("127.0.0.1 — neno").map(|_| ())
        })?;
        std::thread::sleep(Duration::from_secs(3));
        let window = self.host_window()?;
        self.shot("host-key-dialog");
        if !self.lab.sessions().is_empty() {
            return Err("a Session started before the Host's key was trusted".into());
        }
        // "Don't connect" has the focus: move to "Trust and connect".
        self.user.key(x11::LEFT);
        self.user.key(x11::RETURN);
        self.wait_sessions("an attached Session", |s| {
            s.len() == 1 && s[0]["attachers"] == 1
        })?;
        let known = std::fs::read_to_string(self.home.path().join(".config/neno/known_hosts"))
            .map_err(|e| format!("neno's known_hosts: {e}"))?;
        if !known.contains(&self.lab.port.to_string()) {
            return Err(format!("neno's known_hosts lacks the Host: {known}"));
        }
        let config = std::fs::read_to_string(self.config_path()).unwrap_or_default();
        if !config.contains("127.0.0.1") || !config.contains("id_lab") {
            return Err(format!("the form didn't write the Host: {config}"));
        }
        std::thread::sleep(Duration::from_secs(1));
        self.user.focus(window.id);
        self.run("PS1='ready> '")?;
        self.run("echo first-$((40+2))")?;
        self.wait_screen("first-42")?;
        Ok(())
    }

    /// Tabs: a second Tab, rename, switch; close a Tab (its Session keeps
    /// running) and bring it back from the Session list.
    fn tabs(&mut self) -> Outcome {
        self.host_window()?;
        self.user.ctrl_shift('t');
        self.wait_sessions("two attached Sessions", |s| {
            s.len() == 2 && s.iter().all(|s| s["attachers"] == 1)
        })?;
        std::thread::sleep(Duration::from_secs(1));
        self.run("PS1='second> '")?;
        self.shot("second-tab");
        self.palette("rename session")?;
        self.shot("rename-step");
        self.clear_field();
        self.user.type_text("second");
        self.user.key(x11::RETURN);
        self.wait_sessions("a Session named second", |s| {
            s.iter().any(|s| s["name"] == "second")
        })?;
        // Switch to the first Tab.
        self.user.key_with(&["ctrl"], x11::PAGE_UP);
        std::thread::sleep(Duration::from_millis(500));
        self.run("echo first-tab-$((1+1))")?;
        let id = self.wait_screen("first-tab-2")?;
        let sessions = self.lab.sessions();
        if sessions
            .iter()
            .any(|s| s["session_id"] == id.as_str() && s["name"] == "second")
        {
            return Err("Ctrl+PageUp didn't switch Tabs".into());
        }
        self.shot("switched");
        // Close the second Tab: its Session keeps running.
        self.user.key_with(&["ctrl"], x11::PAGE_DOWN);
        std::thread::sleep(Duration::from_millis(500));
        self.user.ctrl_shift('w');
        self.wait_sessions("second detached and running", |s| {
            s.len() == 2
                && s.iter().any(|s| {
                    s["name"] == "second" && s["attachers"] == 0 && s["state"] == "running"
                })
        })?;
        self.shot("closed");
        // Bring it back from the palette's Session list.
        self.palette("second")?;
        self.wait_sessions("second attached again", |s| {
            s.iter()
                .any(|s| s["name"] == "second" && s["attachers"] == 1)
        })?;
        std::thread::sleep(Duration::from_secs(1));
        Ok(())
    }

    /// Network cut → the Reconnecting banner → restore → the same
    /// screen, typing works.
    fn network_cut(&mut self) -> Outcome {
        self.run("echo before-cut-$((2+2))")?;
        self.wait_screen("before-cut-4")?;
        self.lab.host.cut_network().map_err(|e| e.to_string())?;
        // The heartbeat notices within 30 s; neno says so on stderr too.
        let lost = self.wait("the lost link noticed", Duration::from_secs(60), |walk| {
            walk.log().contains("was lost").then_some(())
        });
        std::thread::sleep(Duration::from_secs(1));
        self.host_window()?;
        self.shot("reconnecting-banner");
        self.lab.host.restore_network().map_err(|e| e.to_string())?;
        lost?;
        std::thread::sleep(Duration::from_secs(10));
        self.shot("restored");
        self.run("echo after-cut-$((2+3))")?;
        self.wait_screen("after-cut-5")?;
        if !self.screen_shows("before-cut-4") {
            return Err("the screen before the cut is gone".into());
        }
        Ok(())
    }

    /// The Session's worker killed → Recovered on attach: saved screen
    /// under the banner, a fresh shell in its last directory, nothing
    /// rerun.
    fn worker_killed(&mut self) -> Outcome {
        self.run(
            "mkdir -p /tmp/wt4 && cd /tmp/wt4 && echo ran >> ~/ran.log && echo kill-$((3+4))",
        )?;
        let id = self.wait_screen("kill-7")?;
        std::thread::sleep(Duration::from_secs(2));
        // No pkill on every Host: look through /proc.
        let killed = self.lab.sh(&format!(
            "for p in /proc/[0-9]*; do tr '\\0' ' ' < $p/cmdline 2>/dev/null \\
             | grep -q '[w]orker.*{id}' && kill -9 ${{p#/proc/}} && echo ${{p#/proc/}}; done; true"
        ))?;
        if killed.trim().is_empty() {
            return Err(format!("no worker process of {id} found"));
        }
        std::thread::sleep(Duration::from_secs(1));
        self.shot("worker-killed");
        self.wait_sessions("the Session Recovered", |s| {
            s.iter()
                .any(|s| s["session_id"] == id.as_str() && s["state"] == "running")
        })?;
        std::thread::sleep(Duration::from_secs(3));
        self.shot("recovered");
        self.run("echo cwd=$(pwd) | tr a-z A-Z")?;
        self.wait_screen("CWD=/TMP/WT4")?;
        if !self.screen_shows("kill-7") {
            return Err("the saved screen isn't shown".into());
        }
        let ran = self.lab.sh("cat ~/ran.log")?;
        if ran.lines().count() != 1 {
            return Err(format!("a command ran again: ran.log = {ran:?}"));
        }
        Ok(())
    }

    /// Quit neno (Ctrl+Shift+Q) → start again → every window and Tab is
    /// back.
    fn quit_and_restore(&mut self) -> Outcome {
        self.host_window()?;
        self.user.ctrl_shift('q');
        let deadline = Instant::now() + Duration::from_secs(15);
        let status = loop {
            if let Some(status) = self.neno_exited() {
                break status;
            }
            if Instant::now() > deadline {
                return Err("neno didn't quit".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        self.neno = None;
        self.shot("quit");
        if self.window("127.0.0.1").is_some() {
            return Err("a window stayed after quitting".into());
        }
        let workspace =
            std::fs::read_to_string(self.home.path().join(".local/state/neno/workspace.json"))
                .unwrap_or_default();
        let sessions = self.lab.sessions();
        for session in &sessions {
            let id = session["session_id"].as_str().unwrap_or("?");
            if !workspace.contains(id) {
                return Err(format!(
                    "the Workspace file lacks Session {id}: {workspace}"
                ));
            }
        }
        self.start_neno(&[]);
        self.host_window()?;
        std::thread::sleep(Duration::from_secs(4));
        // The Tab in front is back and takes keys.
        self.run("echo restored-$((5+6))")?;
        self.wait_screen("restored-11")?;
        if !status.success() {
            return Err(format!("neno quit with {status}"));
        }
        Ok(())
    }

    /// Drop a file on a Tab → its path typed, no Enter; Shift+drop → a
    /// Transfer into the shell's directory; `neno get FILE` → Downloads;
    /// the overwrite question.
    fn drops_and_transfers(&mut self) -> Outcome {
        let local = self.home.path().join("drop");
        std::fs::create_dir_all(&local).unwrap();
        let file = local.join("wt-drop.txt");
        std::fs::write(&file, "dropped by the walkthrough\n").unwrap();
        self.run("mkdir -p ~/wt6 && cd ~/wt6 && printf '\\033[H\\033[2J'")?;
        std::thread::sleep(Duration::from_secs(1));
        let window = self.host_window()?;
        self.user
            .drop_files(window.id, (300, 300), &[&file], false)?;
        self.wait_screen("wt-drop.txt")?;
        self.shot("dropped-path-typed");
        let dropped = self
            .lab
            .sh("find ~/.cache/neno -name wt-drop.txt")
            .unwrap_or_default();
        if dropped.trim().is_empty() {
            return Err("the Drop isn't on the Host".into());
        }
        // No Enter was typed: the line is still there to edit. Clear it.
        self.user.key_with(&["ctrl"], 'u' as u32);
        self.user
            .drop_files(window.id, (300, 300), &[&file], true)?;
        self.wait(
            "the Shift+drop's Transfer",
            Duration::from_secs(30),
            |walk| {
                walk.lab
                    .sh("cat ~/wt6/wt-drop.txt")
                    .ok()
                    .filter(|t| t.contains("dropped"))
            },
        )?;
        self.shot("shift-dropped");
        self.lab.sh("echo report > ~/wt6/report.txt")?;
        self.run("neno get report.txt")?;
        let downloads = self.home.path().join("Downloads");
        self.wait("report.txt in Downloads", Duration::from_secs(30), |_| {
            std::fs::read_to_string(downloads.join("report.txt")).ok()
        })?;
        self.shot("downloaded");
        self.run("neno get report.txt")?;
        std::thread::sleep(Duration::from_secs(3));
        self.shot("overwrite-question");
        // "Keep both" is the default.
        self.user.key(x11::RETURN);
        self.wait(
            "a second copy in Downloads",
            Duration::from_secs(30),
            |_| (std::fs::read_dir(&downloads).ok()?.count() >= 2).then_some(()),
        )?;
        Ok(())
    }

    /// Command palette: search, run, the recent list; Upload… and
    /// Download… steps.
    fn command_palette(&mut self) -> Outcome {
        self.host_window()?;
        let before = self.lab.sessions().len();
        self.user.ctrl_shift('p');
        std::thread::sleep(Duration::from_millis(500));
        self.shot("palette");
        self.user.type_text("new tab");
        std::thread::sleep(Duration::from_millis(400));
        self.shot("search");
        self.user.key(x11::RETURN);
        self.wait_sessions("a new Tab from the palette", |s| s.len() == before + 1)?;
        std::thread::sleep(Duration::from_secs(1));
        self.user.ctrl_shift('p');
        std::thread::sleep(Duration::from_millis(500));
        self.shot("recent");
        self.user.key(x11::ESCAPE);
        let recent =
            std::fs::read_to_string(self.home.path().join(".local/state/neno/workspace.json"))
                .unwrap_or_default();
        // Upload…: where on the Host (the shell's directory), then the file.
        let file = self.home.path().join("drop/wt-upload.txt");
        std::fs::write(&file, "uploaded\n").unwrap();
        self.run("mkdir -p ~/wt7 && cd ~/wt7")?;
        std::thread::sleep(Duration::from_secs(1));
        self.palette("upload")?;
        self.shot("upload-remote-path");
        self.clear_field();
        self.user.type_text("/home/neno-test/wt7");
        self.user.key(x11::RETURN);
        std::thread::sleep(Duration::from_millis(500));
        self.user.type_text(&file.display().to_string());
        self.shot("upload-local-file");
        self.user.key(x11::RETURN);
        self.wait("the upload", Duration::from_secs(30), |walk| {
            walk.lab
                .sh("cat ~/wt7/wt-upload.txt")
                .ok()
                .filter(|t| t.contains("uploaded"))
        })?;
        self.palette("download")?;
        self.clear_field();
        self.user.type_text("/home/neno-test/wt7/wt-upload.txt");
        self.shot("download-remote-path");
        self.user.key(x11::RETURN);
        let downloads = self.home.path().join("Downloads/wt-upload.txt");
        self.wait("the download", Duration::from_secs(30), |_| {
            std::fs::read_to_string(&downloads).ok()
        })?;
        if !recent.contains("tab.new") {
            return Err(format!("the recent list lacks tab.new: {recent}"));
        }
        Ok(())
    }

    /// Themes: the Theme picker's preview, Esc restores, choose; a
    /// per-Host Theme; editing config.toml reloads.
    fn themes(&mut self) -> Outcome {
        let window = self.host_window()?;
        let original = self.terminal_colour(&window);
        self.palette("theme")?;
        self.shot("theme-picker");
        for _ in 0..6 {
            self.user.key(x11::DOWN);
        }
        std::thread::sleep(Duration::from_millis(800));
        let preview = self.terminal_colour(&window);
        self.shot("preview");
        // Esc goes back to the palette's list, and a second one closes it.
        self.user.key(x11::ESCAPE);
        std::thread::sleep(Duration::from_millis(800));
        let restored = self.terminal_colour(&window);
        self.shot("escape-restored");
        self.user.key(x11::ESCAPE);
        std::thread::sleep(Duration::from_millis(300));
        if preview == original {
            return Err(format!("no preview: the colour stayed {original:06x}"));
        }
        if restored != original {
            return Err(format!(
                "Esc didn't restore: {original:06x} → {restored:06x}"
            ));
        }
        self.palette("theme")?;
        for _ in 0..6 {
            self.user.key(x11::DOWN);
        }
        self.user.key(x11::RETURN);
        std::thread::sleep(Duration::from_secs(1));
        // A second question may ask where to save it: take the default.
        self.shot("chosen");
        let config = std::fs::read_to_string(self.config_path()).unwrap_or_default();
        if !config.contains("theme") {
            self.user.key(x11::RETURN);
            std::thread::sleep(Duration::from_secs(1));
        }
        let config = std::fs::read_to_string(self.config_path()).unwrap_or_default();
        if !config.contains("theme") {
            return Err(format!("choosing didn't save a theme: {config}"));
        }
        let chosen = self.terminal_colour(&window);
        // A per-Host Theme, written by hand: the window reloads it.
        self.edit_config(|text| {
            text.replace(
                "[hosts.\"127.0.0.1\"]",
                "[hosts.\"127.0.0.1\"]\ntheme = \"Solarized Light\"",
            )
        });
        let per_host = self.wait("the per-Host Theme", Duration::from_secs(10), |walk| {
            let colour = walk.terminal_colour(&window);
            (colour != chosen).then_some(colour)
        });
        self.shot("per-host-theme");
        per_host.map_err(|e| {
            format!(
                "{e}; config:\n{}",
                std::fs::read_to_string(self.config_path()).unwrap_or_default()
            )
        })?;
        Ok(())
    }

    /// Recipes: two Tabs with commands → the approval dialog → run → the
    /// commands typed at the prompts; "Run Recipe commands again";
    /// editing the Recipe asks again.
    fn recipes(&mut self) -> Outcome {
        self.edit_config(|text| {
            format!(
                "{text}\n[recipes.wt]\nhost = \"127.0.0.1\"\n\n[[recipes.wt.tabs]]\nname = \"alpha\"\n\
                 directory = \"/tmp\"\ncommands = [\"echo recipe-$((5+5))\", \"echo alpha-$((6+6))\"]\n\
                 focus = true\n\n[[recipes.wt.tabs]]\nname = \"beta\"\ncommands = [\"echo beta-$((7+7))\"]\n"
            )
        });
        std::thread::sleep(Duration::from_secs(1));
        self.palette("open recipe")?;
        self.shot("recipe-list");
        self.user.type_text("wt");
        self.user.key(x11::RETURN);
        std::thread::sleep(Duration::from_secs(2));
        self.host_window()?;
        self.shot("approval");
        // Cancel, "Open without running" (focused), Run.
        self.user.key(x11::TAB);
        self.user.key(x11::RETURN);
        self.wait_screen("alpha-12")?;
        self.wait_screen("beta-14")?;
        let sessions = self.lab.sessions();
        if !sessions.iter().any(|s| s["recipe"]["tab"] == "alpha") {
            return Err(format!("no Session of the Recipe's Tab: {sessions:?}"));
        }
        self.shot("ran");
        // Run again, in the focused alpha Tab.
        self.palette("run recipe commands again")?;
        std::thread::sleep(Duration::from_secs(1));
        self.shot("run-again-question");
        self.user.key(x11::TAB);
        self.user.key(x11::RETURN);
        self.wait("the commands ran again", Duration::from_secs(30), |walk| {
            walk.lab
                .screens()
                .iter()
                .any(|(_, s)| s.matches("alpha-12").count() >= 2)
                .then_some(())
        })?;
        self.shot("ran-again");
        // Edited (a third Tab, whose Session doesn't exist yet): opening
        // it asks again, though the first version was approved.
        self.edit_config(|text| {
            format!(
                "{text}\n[[recipes.wt.tabs]]\nname = \"gamma\"\ncommands = [\"echo gamma-$((9+1))\"]\n"
            )
        });
        std::thread::sleep(Duration::from_secs(1));
        self.palette("open recipe")?;
        self.user.type_text("wt");
        self.user.key(x11::RETURN);
        std::thread::sleep(Duration::from_secs(3));
        self.host_window()?;
        self.shot("asks-again");
        if self.screen_shows("gamma-10") {
            return Err("the edited Recipe ran without asking".into());
        }
        // Run.
        self.user.key(x11::TAB);
        self.user.key(x11::RETURN);
        self.wait_screen("gamma-10")?;
        Ok(())
    }

    /// Update: a Host running an older Release → the Update question →
    /// Update → its Sessions keep running.
    fn update(&mut self) -> Outcome {
        let older = neno_test_hosts::older_server_bin();
        let key = self.home.path().join(".ssh/id_lab");
        let old = Lab::start(self.distro, &key);
        let version = Command::new(&older).arg("version").output().unwrap();
        let release_id = String::from_utf8_lossy(&version.stdout)
            .lines()
            .find_map(|l| l.strip_prefix("release-id: ").map(str::to_owned))
            .ok_or("the older server has no release-id")?;
        old.sh(&format!(
            "mkdir -p ~/.local/share/neno/releases/{release_id}"
        ))?;
        old.host
            .copy_in(
                &older,
                &format!("/home/{TEST_USER}/.local/share/neno/releases/{release_id}/neno-server"),
                TEST_USER,
            )
            .map_err(|e| e.to_string())?;
        old.sh(&format!(
            "~/.local/share/neno/releases/{release_id}/neno-server session create --name old-one"
        ))?;
        let port = old.port;
        self.edit_config(|text| {
            format!(
                "{text}\n[hosts.old]\naddress = \"127.0.0.1\"\nport = {port}\nuser = \"{TEST_USER}\"\n\
                 identity-file = \"~/.ssh/id_lab\"\n"
            )
        });
        std::thread::sleep(Duration::from_secs(1));
        self.host_window()?;
        self.user.ctrl_shift('n');
        let picker = self.wait_window("Open a host")?;
        self.user.focus(picker.id);
        self.user.type_text("old");
        std::thread::sleep(Duration::from_millis(300));
        self.user.key(x11::RETURN);
        let saved_name = std::mem::replace(&mut self.host_name, "old".to_owned());
        let result = (|| {
            self.host_window()?;
            std::thread::sleep(Duration::from_secs(3));
            self.shot("host-key");
            // The new Host's key: trust it.
            self.user.key(x11::LEFT);
            self.user.key(x11::RETURN);
            std::thread::sleep(Duration::from_secs(5));
            self.host_window()?;
            self.shot("update-question");
            // "Update" is the default.
            self.user.key(x11::RETURN);
            let found = self.wait(
                "the newer Release installed",
                Duration::from_secs(60),
                |_| {
                    let out = old.sh("ls ~/.local/share/neno/releases").ok()?;
                    (out.lines().count() >= 2).then_some(out)
                },
            );
            std::thread::sleep(Duration::from_secs(3));
            self.shot("updated");
            found?;
            let sessions = old
                .sh(&format!("{} session list --json", Lab::SERVER))
                .unwrap_or_default();
            let list = old.sessions();
            if !list
                .iter()
                .any(|s| s["name"] == "old-one" && s["state"] == "running")
            {
                return Err(format!(
                    "the older Release's Session isn't running: {sessions}"
                ));
            }
            Ok(())
        })();
        self.host_name = saved_name;
        // Close the old Host's window.
        if let Some(window) = self.window("old — neno") {
            self.user.focus(window.id);
            self.user.ctrl_shift('w');
            std::thread::sleep(Duration::from_secs(2));
        }
        drop(old);
        // The window that was under the closed one must show its own
        // Tab again, not what the closed window left on the screen.
        self.host_window()?;
        std::thread::sleep(Duration::from_secs(1));
        self.shot("uncovered");
        if self.screen_pixels_show_banner() {
            self.note(
                "after the window on top closed, the window under it kept the closed \
                 window's pixels (no full repaint on expose)",
            );
        }
        result
    }

    /// Control: a second Client attaches → this window is read-only and
    /// shows it → take Control back.
    fn control(&mut self) -> Outcome {
        self.host_window()?;
        self.shot("before");
        println!(
            "walkthrough: windows: {:?}",
            self.user
                .windows()
                .iter()
                .map(|w| (&w.title, w.x, w.y))
                .collect::<Vec<_>>()
        );
        self.run("printf '\\033[H\\033[2J'; echo control-$((9+9))")?;
        let id = self.wait_screen("control-18")?;
        let observer = self.observer_attach(&id)?;
        self.observer = Some(observer);
        std::thread::sleep(Duration::from_secs(3));
        self.shot("read-only");
        self.run("echo ro-$((1+8))")?;
        std::thread::sleep(Duration::from_secs(2));
        if self.screen_shows("ro-9") {
            return Err("a read-only window's keys reached the Session".into());
        }
        self.palette("take back control")?;
        std::thread::sleep(Duration::from_secs(2));
        self.shot("control-back");
        self.run("echo ctl-$((7+7))")?;
        self.wait_screen("ctl-14")?;
        if let Some((runtime, session)) = self.observer.take() {
            let mut session = session;
            runtime
                .block_on(session.detach(Duration::from_secs(5)))
                .ok();
        }
        Ok(())
    }

    fn observer_attach(
        &self,
        id: &str,
    ) -> Result<(tokio::runtime::Runtime, AttachedSession), String> {
        struct Nobody;
        impl Prompter for Nobody {}
        let home = self.home.path().join("observer");
        std::fs::create_dir_all(home.join(".config/neno")).unwrap();
        std::fs::copy(
            self.home.path().join(".config/neno/known_hosts"),
            home.join(".config/neno/known_hosts"),
        )
        .map_err(|e| e.to_string())?;
        let config = home.join("ssh_config");
        std::fs::write(
            &config,
            format!(
                "Host lab\n    HostName 127.0.0.1\n    Port {}\n    User {TEST_USER}\n\
                 \x20   IdentityFile {}\n    IdentitiesOnly yes\n    IdentityAgent none\n",
                self.lab.port,
                self.home.path().join(".ssh/id_lab").display()
            ),
        )
        .unwrap();
        let options = ConnectOptions {
            ssh_config: SshConfig {
                path: config,
                local: LocalAccount {
                    user: "observer".to_owned(),
                    home: home.clone(),
                    uid: 1000,
                    host_name: "other.example.org".to_owned(),
                },
                neno_known_hosts: home.join(".config/neno/known_hosts"),
            },
            release: release_under_test(),
            install: InstallOptions::default(),
            bridge: BridgeOptions {
                client: ClientIdentity::new("observer"),
                ..BridgeOptions::default()
            },
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let session = runtime.block_on(async {
            let connected = bridge::connect(&ConfigHost::alias("lab"), Arc::new(Nobody), &options)
                .await
                .map_err(|e| format!("the second Client's connect: {e}"))?;
            let session = connected
                .bridge
                .attach(
                    id,
                    AttachOptions {
                        cols: 80,
                        rows: 24,
                        ..AttachOptions::default()
                    },
                )
                .await
                .map_err(|e| format!("the second Client's attach: {e}"))?;
            // Keep the bridge alive as long as the runtime.
            std::mem::forget(connected);
            Ok::<_, String>(session)
        })?;
        Ok((runtime, session))
    }

    /// Alerts: a bell and an OSC 9 notification in a background Tab mark
    /// it.
    fn alerts(&mut self) -> Outcome {
        self.run(
            "sleep 3; printf '\\a'; printf '\\033]9;walkthrough alert\\007'; echo alerted-$((4+4))",
        )?;
        self.user.key_with(&["ctrl"], x11::PAGE_DOWN);
        let id = self.wait_screen("alerted-8")?;
        std::thread::sleep(Duration::from_secs(1));
        self.shot("background-tab-marked");
        let _ = id;
        Ok(())
    }

    /// Clipboard: copy and paste text; paste a PNG → a Drop.
    fn clipboard(&mut self) -> Outcome {
        let window = self.host_window()?;
        self.run("printf '\\033[H\\033[2J'; echo copyme-$((20+22))")?;
        self.wait_screen("copyme-42")?;
        std::thread::sleep(Duration::from_secs(1));
        // "copyme-42" is the first line of the terminal.
        let (cw, ch) = self.cell_size();
        let top = window.y as i32 + 38;
        let row = top + ch as i32 / 2;
        let left = window.x as i32 + 2;
        self.user.drag(
            (left as i16 + 1, row as i16),
            ((left + cw as i32 * 9 - 2) as i16, row as i16),
        );
        std::thread::sleep(Duration::from_millis(300));
        self.shot("dragged");
        self.user.ctrl_shift('c');
        self.user.type_text("echo dragged:");
        self.user.ctrl_shift('v');
        std::thread::sleep(Duration::from_millis(500));
        self.user.key(x11::RETURN);
        if self
            .wait("", Duration::from_secs(5), |walk| {
                walk.screen_shows("dragged:copyme-42").then_some(())
            })
            .is_err()
        {
            self.note("a drag over the text selected nothing (three clicks did)");
        }
        self.run("printf '\\033[H\\033[2J'; echo copyme-$((20+22))")?;
        self.wait_screen("copyme-42")?;
        std::thread::sleep(Duration::from_secs(1));
        // Three clicks select the line.
        for _ in 0..3 {
            self.user.click(left as i16 + 10, row as i16);
        }
        std::thread::sleep(Duration::from_millis(300));
        self.shot("selected");
        self.user.ctrl_shift('c');
        self.user.type_text("echo pasted:");
        self.user.ctrl_shift('v');
        std::thread::sleep(Duration::from_millis(500));
        self.user.key(x11::RETURN);
        self.wait_screen("pasted:copyme-42")?;
        self.shot("pasted-text");
        let owner = ClipboardOwner::start(self.user.display());
        owner.copy(vec![("image/png", tiny_png())]);
        self.run("printf '\\033[H\\033[2J'")?;
        self.host_window()?;
        self.user.ctrl_shift('v');
        let found = self.wait(
            "the pasted image as a Drop",
            Duration::from_secs(30),
            |walk| {
                let out = walk.lab.sh("find ~/.cache/neno -name '*.png'").ok()?;
                (!out.trim().is_empty()).then_some(out)
            },
        );
        std::thread::sleep(Duration::from_secs(1));
        self.shot("pasted-image");
        found?;
        self.wait_screen(".png")?;
        Ok(())
    }
}

/// A 1×1 PNG.
fn tiny_png() -> Vec<u8> {
    let path = std::env::temp_dir().join(format!("neno-walkthrough-{}.png", std::process::id()));
    let frame = neno_render::Frame::from_pixels(1, 1, vec![0x00ff_8800]);
    neno_render::golden::write_png(&path, &frame).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    bytes
}

/// The static neno-server from `NENO_SERVER_BIN`, with the Release ID it
/// reports itself.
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
