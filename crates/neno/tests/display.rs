//! Display test (Seams 1 and 3): the desktop app on the display in the
//! environment (Wayland if `WAYLAND_DISPLAY` is set, else X11) shows a live
//! Session on a container Host, reached over SSH with a key, with the
//! Client's `neno-server` installed on the way.
//!
//! - In this process, the app (`neno::app::Client`) opens a window on the
//!   Host; the test types through the app's key path, resizes the window
//!   through the display server, watches that nothing redraws while idle,
//!   and closes the window, which detaches the Session.
//! - Then the real binary, `neno --connect lab-agent`, logs in with an
//!   ssh-agent, opens its window and attaches a new Session, using next to
//!   no CPU while idle; it reloads its config file when it is saved, and
//!   reports a mistake in it; killing it leaves the Session running.
//!
//! Skipped unless `NENO_DISPLAY_TESTS=1` and `NENO_CONTAINER_TESTS=1`;
//! needs `NENO_SERVER_BIN` (a static `neno-server`), `ssh-keygen`,
//! `ssh-keyscan`, `ssh-agent` and `ssh-add`. Run it once per backend:
//!
//! ```sh
//! export NENO_DISPLAY_TESTS=1 NENO_CONTAINER_TESTS=1 NENO_SERVER_BIN=$(cargo xtask build-server)
//! cargo test -p neno --test display                     # Wayland
//! WAYLAND_DISPLAY= cargo test -p neno --test display    # X11
//! ```
//!
//! An argument keeps the test only if its name
//! (`a_window_shows_a_live_session_on_almalinux_9`) contains it, as
//! `cargo xtask ci hosts --distro` passes it.

mod common;

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::keys::typing;
use neno::app::{Client, Connector};
use neno_client_core::bridge::{
    self, BridgeOptions, ClientIdentity, ConnectOptions, SessionState, SessionSummary,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{LocalAccount, Prompter, SshConfig};
use neno_platform::{App, Event, Platform, WindowId};
use neno_render::{FontSettings, Fonts, GridSize, TerminalRenderer};
use neno_test_hosts::{Distro, Host, TEST_USER};

const NAME: &str = "a_window_shows_a_live_session_on_almalinux_9";
const TIMEOUT: Duration = Duration::from_secs(90);

fn main() {
    let wanted = std::env::args().skip(1).find(|arg| !arg.starts_with('-'));
    if wanted.is_some_and(|filter| !NAME.contains(&filter)) {
        println!("display: filtered out");
        return;
    }
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1")
        || !neno_test_hosts::enabled()
    {
        println!("display: skipped (set NENO_DISPLAY_TESTS=1 and NENO_CONTAINER_TESTS=1 to run)");
        return;
    }
    let lab = Lab::start(Distro::AlmaLinux9);
    in_process(&lab);
    binary(&lab);
    println!("test {NAME} ... ok");
}

/// A container Host, and a home directory whose `~/.ssh/config` names it
/// `lab`, with a key it accepts and its host key in `~/.ssh/known_hosts`.
struct Lab {
    _host: Host,
    home: tempfile::TempDir,
}

impl Lab {
    fn start(distro: Distro) -> Lab {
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
                 \x20   IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n    IdentityAgent none\n\
                 Host lab-agent\n    HostName 127.0.0.1\n    Port {port}\n    User {TEST_USER}\n"
            ),
        )
        .unwrap();
        // As if the user had accepted it with `ssh lab` once: neno asks
        // nothing yet.
        let scan = Command::new("ssh-keyscan")
            .args(["-p", &port.to_string(), "127.0.0.1"])
            .stderr(Stdio::null())
            .output()
            .expect("run ssh-keyscan");
        assert!(!scan.stdout.is_empty(), "ssh-keyscan found no host key");
        std::fs::write(ssh.join("known_hosts"), &scan.stdout).unwrap();
        Lab { _host: host, home }
    }

    fn options(&self, client: &str) -> ConnectOptions {
        ConnectOptions {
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
            release: release_under_test(),
            install: InstallOptions::default(),
            bridge: BridgeOptions {
                client: ClientIdentity::new(client),
                ..BridgeOptions::default()
            },
        }
    }

    /// The Host's Sessions, as another Client sees them.
    fn sessions(&self) -> Vec<SessionSummary> {
        struct Nobody;
        impl Prompter for Nobody {}
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let connected = bridge::connect(
                &ConfigHost::alias("lab"),
                Arc::new(Nobody),
                &self.options("observer"),
            )
            .await
            .expect("connect to look at the Sessions");
            let sessions = connected.bridge.list_sessions().await.expect("list");
            connected.bridge.close().await;
            sessions
        })
    }

    fn wait_for_sessions(&self, what: &str, check: impl Fn(&[SessionSummary]) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let sessions = self.sessions();
            if check(&sessions) {
                return;
            }
            assert!(Instant::now() < deadline, "{what}: {sessions:?}");
            std::thread::sleep(Duration::from_millis(500));
        }
    }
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

/// The app in this process, driven step by step.
fn in_process(lab: &Lab) {
    let options = lab.options("desk");
    let connector = Connector::Hosts {
        // The Local Host isn't used here.
        local_env: Vec::new(),
        ssh_config: options.ssh_config,
        options: Box::new(HostSessionsOptions {
            client: ClientRelease::new(options.release, OLDEST_SUPPORTED_SERVER)
                .expect("the Release under test"),
            install: options.install,
            bridge: options.bridge,
            answers: None,
        }),
    };
    let client = Client::new(connector, vec![ConfigHost::alias("lab")]).with_fonts(Fonts::embedded);
    let report = Arc::new(Mutex::new(Report::default()));
    let driver = Driver {
        client,
        start: Instant::now(),
        window: None,
        step: Step::Prompt,
        redraws: 0,
        report: report.clone(),
    };
    neno_platform::run(driver).expect("run the event loop");

    let report = report.lock().unwrap();
    println!(
        "display: {} window; first frame after {:?}; Session sizes {:?}; redraws while idle: {:?}",
        if report.wayland { "Wayland" } else { "X11" },
        report.first_frame,
        report
            .sizes
            .iter()
            .map(|g| format!("{}x{}", g.cols, g.rows))
            .collect::<Vec<_>>(),
        report.idle_redraws,
    );
    if let Some(failure) = &report.failure {
        panic!("display: {failure}");
    }
    assert!(report.closed, "the window never closed");
    // The display server may ask for one more frame (an expose); a window
    // that keeps drawing while idle fails.
    assert!(
        report.idle_redraws.is_some_and(|n| n <= 1),
        "redraws while idle: {:?}",
        report.idle_redraws
    );
    // Closing the window detached the Session; it keeps running.
    lab.wait_for_sessions(
        "one detached Session after closing the window",
        |sessions| {
            sessions.len() == 1
                && sessions[0].state == SessionState::Running
                && sessions[0].attachers == Some(0)
        },
    );
}

#[derive(Default)]
struct Report {
    wayland: bool,
    first_frame: Option<Duration>,
    sizes: Vec<GridSize>,
    idle_redraws: Option<u32>,
    closed: bool,
    failure: Option<String>,
}

#[derive(Debug)]
enum Step {
    Prompt,
    Size { expected: GridSize },
    Resize { from: (u32, u32) },
    Resized { expected: GridSize },
    Settle { until: Instant },
    Idle { until: Instant, redraws: u32 },
    Closing,
}

struct Driver {
    client: Client,
    start: Instant,
    window: Option<WindowId>,
    step: Step,
    redraws: u32,
    report: Arc<Mutex<Report>>,
}

impl Driver {
    fn shown(&self) -> String {
        self.window
            .and_then(|id| self.client.window(id))
            .map(|connection| connection.shown_text())
            .unwrap_or_default()
    }

    /// What fits the window below its title bar now, by the renderer's
    /// rule.
    fn grid(platform: &mut Platform<'_>, id: WindowId) -> GridSize {
        let window = platform.window(id).expect("open");
        let (width, height) = window.size();
        let scale = window.scale_factor();
        let title_bar = (38.0 * scale).round() as u32;
        TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), scale)
            .unwrap()
            .grid_size(width, height - title_bar)
    }

    fn type_text(&mut self, platform: &mut Platform<'_>, text: &str) {
        let id = self.window.expect("open");
        for key in typing(text) {
            self.client.event(platform, id, Event::Key(key));
        }
    }

    fn fail(&mut self, platform: &mut Platform<'_>, failure: String) {
        self.report.lock().unwrap().failure = Some(failure);
        platform.exit();
    }

    /// Moves on when the window shows what the step waits for.
    fn advance(&mut self, platform: &mut Platform<'_>) {
        let Some(id) = self.window else { return };
        if self.client.window(id).is_none() {
            // Closed and detached: the client core ends the loop.
            self.report.lock().unwrap().closed = true;
            return;
        }
        if self.start.elapsed() > TIMEOUT {
            let failure = format!(
                "timed out at {:?}; the window shows:\n{}",
                self.step,
                self.shown()
            );
            return self.fail(platform, failure);
        }
        let shown = self.shown();
        let now = Instant::now();
        match self.step {
            Step::Prompt => {
                let prompt = shown.lines().rev().find(|line| !line.is_empty());
                if prompt.is_some_and(|line| line.ends_with('$')) {
                    // The test account's prompt varies by distro: set one.
                    self.type_text(platform, "PS1='ready> '; stty size\r");
                    self.step = Step::Size {
                        expected: Driver::grid(platform, id),
                    };
                } else if shown.contains("Could not") {
                    let failure = format!("the window failed:\n{shown}");
                    self.fail(platform, failure);
                }
            }
            Step::Size { expected } => {
                if shown.contains(&format!("\n{} {}", expected.rows, expected.cols)) {
                    self.report.lock().unwrap().sizes.push(expected);
                    let window = platform.window(id).expect("open");
                    let from = window.size();
                    window.request_size(from.0 + 160, from.1 + 96);
                    self.step = Step::Resize { from };
                }
            }
            Step::Resize { from } => {
                let size = platform.window(id).expect("open").size();
                if size != from {
                    self.type_text(platform, "clear; stty size\r");
                    self.step = Step::Resized {
                        expected: Driver::grid(platform, id),
                    };
                }
            }
            Step::Resized { expected } => {
                if shown.contains(&format!("\n{} {}", expected.rows, expected.cols)) {
                    self.report.lock().unwrap().sizes.push(expected);
                    self.step = Step::Settle {
                        until: now + Duration::from_millis(500),
                    };
                }
            }
            Step::Settle { until } => {
                if now >= until {
                    self.step = Step::Idle {
                        until: now + Duration::from_millis(1500),
                        redraws: self.redraws,
                    };
                }
            }
            Step::Idle { until, redraws } => {
                if now >= until {
                    self.report.lock().unwrap().idle_redraws = Some(self.redraws - redraws);
                    self.step = Step::Closing;
                    self.client.event(platform, id, Event::CloseRequested);
                }
            }
            Step::Closing => {}
        }
    }
}

impl App for Driver {
    fn started(&mut self, platform: &mut Platform<'_>) {
        self.report.lock().unwrap().wayland = platform.is_wayland();
        self.client.started(platform);
        self.window = self.client.windows().next().map(|(id, _)| id);
        if self.window.is_none() {
            return self.fail(platform, "no window opened".to_owned());
        }
        // Check on the steps regularly, also while nothing happens.
        let waker = platform.waker();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(250));
                waker.wake();
            }
        });
    }

    fn event(&mut self, platform: &mut Platform<'_>, id: WindowId, event: Event) {
        if event == Event::Redraw {
            self.redraws += 1;
            let mut report = self.report.lock().unwrap();
            if report.first_frame.is_none() {
                report.first_frame = Some(self.start.elapsed());
            }
        }
        self.client.event(platform, id, event);
        self.advance(platform);
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        self.client.woken(platform);
        self.advance(platform);
    }
}

/// The real binary: `neno --connect lab-agent` logs in with the ssh-agent,
/// opens a window and attaches a new Session; killed, it leaves the
/// Session running.
fn binary(lab: &Lab) {
    let before = lab.sessions().len();
    let agent = Agent::start(lab);
    let mut neno = Command::new(env!("CARGO_BIN_EXE_neno"));
    neno.args(["--connect", "lab-agent"])
        .env_clear()
        .env("HOME", lab.home.path())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("NENO_SERVER_BIN", neno_test_hosts::server_bin())
        .env("SSH_AUTH_SOCK", &agent.socket)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for name in [
        "WAYLAND_DISPLAY",
        "DISPLAY",
        "XDG_RUNTIME_DIR",
        "XAUTHORITY",
        "XKB_LOG_LEVEL",
    ] {
        if let Some(value) = std::env::var_os(name) {
            neno.env(name, value);
        }
    }
    let mut child = neno.spawn().expect("start neno");
    let stderr = Arc::new(Mutex::new(String::new()));
    let reader = std::thread::spawn({
        let stderr = stderr.clone();
        let mut pipe = child.stderr.take().expect("piped");
        move || {
            let mut buffer = [0; 4096];
            while let Ok(read @ 1..) = std::io::Read::read(&mut pipe, &mut buffer) {
                let text = String::from_utf8_lossy(&buffer[..read]);
                stderr.lock().unwrap().push_str(&text);
            }
        }
    });
    let attached = |sessions: &[SessionSummary]| {
        sessions.len() == before + 1 && sessions.iter().any(|s| s.attachers == Some(1))
    };
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("neno --connect lab exited early: {status}");
        }
        if attached(&lab.sessions()) {
            break;
        }
        assert!(Instant::now() < deadline, "neno never attached a Session");
        std::thread::sleep(Duration::from_millis(500));
    }
    // Attached and idle: the Client uses (almost) no CPU.
    std::thread::sleep(Duration::from_secs(1));
    let pid = child.id();
    let before_ticks = cpu_ticks(pid);
    std::thread::sleep(Duration::from_secs(5));
    let idle_ticks = cpu_ticks(pid) - before_ticks;
    let rss = std::fs::read_to_string(format!("/proc/{pid}/status"))
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:").map(|kb| kb.trim().to_owned()))
        .unwrap_or_default();
    println!("display: neno idle for 5 s used {idle_ticks} CPU ticks; RSS {rss}");
    // Under 1% of one core (100 ticks a second).
    assert!(
        idle_ticks <= 5,
        "neno busy while idle: {idle_ticks} ticks in 5 s"
    );
    // Saving a config file with a mistake: neno reloads it, keeps the
    // last good one in effect and says why.
    let config = lab.home.path().join(".config/neno/config.toml");
    std::fs::write(&config, "[keys]\n\"tab.nwe\" = []\n").unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while !stderr
        .lock()
        .unwrap()
        .contains("the config file isn't applied")
    {
        assert!(
            Instant::now() < deadline,
            "neno never reported the saved mistake:\n{}",
            stderr.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(stderr.lock().unwrap().contains("keys.\"tab.nwe\""));
    assert!(child.try_wait().unwrap().is_none(), "neno kept running");
    child.kill().unwrap();
    child.wait().unwrap();
    reader.join().unwrap();
    lab.wait_for_sessions("the Session left running by neno", |sessions| {
        sessions.len() == before + 1
            && sessions
                .iter()
                .all(|s| s.state == SessionState::Running && s.attachers == Some(0))
    });
    println!("display: `neno --connect lab-agent` attached a new Session");
}

/// An ssh-agent holding the Host's key, for this test only.
struct Agent {
    process: std::process::Child,
    socket: std::path::PathBuf,
}

impl Agent {
    fn start(lab: &Lab) -> Agent {
        let socket = lab.home.path().join("agent.sock");
        let process = Command::new("ssh-agent")
            .arg("-D")
            .arg("-a")
            .arg(&socket)
            .stdout(Stdio::null())
            .spawn()
            .expect("start ssh-agent");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(Instant::now() < deadline, "ssh-agent never listened");
            std::thread::sleep(Duration::from_millis(20));
        }
        let added = Command::new("ssh-add")
            .arg(lab.home.path().join(".ssh/id_lab"))
            .env("SSH_AUTH_SOCK", &socket)
            .stderr(Stdio::null())
            .status()
            .expect("run ssh-add");
        assert!(added.success());
        Agent { process, socket }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// User and system CPU time of process `pid`, in clock ticks.
fn cpu_ticks(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("the process runs");
    let after_name = &stat[stat.rfind(')').expect("a stat line") + 2..];
    let fields: Vec<&str> = after_name.split(' ').collect();
    // utime and stime are fields 14 and 15 of the line; 12 and 13 here.
    fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
}
