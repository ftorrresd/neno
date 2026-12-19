//! `neno`: the neno Client.
//!
//! `neno --connect <host>` opens a window on a Host, showing a new Session
//! there, or brings that Host's window forward (`local` is the Local Host,
//! this computer, reached without SSH); `neno --recipe <name>` opens a
//! Recipe's Tabs in each Host's window; `neno --new-window` shows the host
//! picker, and so does `neno` alone when a neno is running already; else
//! `neno` alone restores the Workspace, or opens the Local Host when there
//! is nothing to restore (the desktop app is the library's
//! [`neno::app`]). A `neno` already running on this display does it: this
//! process only asks it ([`neno::instance`]).
//!
//! `neno config path|check|schema|fonts` work without a display, so that
//! users and coding agents can find and check the config file, and `neno
//! skill install` installs the skill that teaches coding agents to edit it
//! (ADR 0013). So do `neno --version` and `neno --doctor` ([`doctor`]),
//! which says what keeps neno from working here: the display libraries are
//! loaded only when a window opens (ADR 0010).

mod doctor;
mod licenses;
mod skill;

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use neno::app::{AppConfig, Client, Connector, Look, no_such_recipe};
use neno::instance::{self, Opening, Reached};
use neno_client_core::bridge::BridgeOptions;
use neno_client_core::config::{
    self, CheckContext, Config, ConfigError, Diagnostic, Host, LiveConfig, UserThemes,
};
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{
    ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER, UpdateAnswers,
};
use neno_client_core::ssh::SshConfig;
use neno_client_core::workspace::Workspace;
use neno_render::Fonts;
use sha2::Digest;

#[derive(Parser)]
#[command(
    name = "neno",
    about = "A terminal whose shells outlive it, on this computer and on remote Hosts",
    version = neno_client_core::RELEASE_ID,
    args_conflicts_with_subcommands = true
)]
struct Cli {
    /// Open a window on HOST, showing a new Session there, or bring HOST's
    /// window forward if it has one. HOST is `local` (this computer,
    /// without SSH), a Host from the config file, or an ssh_config alias
    /// or address as `ssh` takes it. Logs in with key files and the
    /// ssh-agent. A neno already running does it.
    #[arg(long, value_name = "HOST")]
    connect: Option<String>,
    /// Open the host picker, to open a Host's window from it (`neno` alone
    /// opens this computer's window when there is nothing to restore). A
    /// neno already running does it.
    #[arg(long, conflicts_with = "connect")]
    new_window: bool,
    /// Open the Recipe NAME from the config file: each Host it uses gets
    /// its window (or brings it forward) with the Recipe's Tabs in it. A
    /// neno already running does it.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["connect", "new_window"])]
    recipe: Option<String>,
    /// Check this computer for what keeps neno from working (the display,
    /// display libraries, the config file) and explain each problem. Works
    /// without a display. Exits with status 1 if anything is an error.
    #[arg(long, conflicts_with_all = ["connect", "new_window", "recipe"])]
    doctor: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Find and check the config file.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Install the skill that teaches coding agents to edit the config file.
    Skill {
        #[command(subcommand)]
        command: SkillCommand,
    },
    /// Print the licence notices of neno and of the third-party code and
    /// fonts in it.
    Licenses,
    /// Describe the neno-server built into this neno as JSON (its Release
    /// ID, size and SHA-256, declared and as inflated), for release checks.
    #[command(hide = true)]
    EmbeddedServer {
        /// Also write the inflated neno-server to FILE.
        #[arg(long, value_name = "FILE")]
        extract: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Print where the config file is (it may not exist yet).
    Path,
    /// Check the config file, and print each problem with its line and
    /// column. Exits with status 1 if there are errors.
    Check {
        /// The file to check, instead of the config file.
        file: Option<PathBuf>,
    },
    /// Print the config file's JSON Schema.
    Schema,
    /// Print the font families neno finds on this computer, one per line:
    /// the names `[font] family` can take.
    Fonts,
}

#[derive(Subcommand)]
enum SkillCommand {
    /// Copy the neno-config skill into Claude Code's skills folder
    /// (~/.claude/skills), so that coding agents on this computer can edit
    /// neno's config file for you.
    Install {
        /// Install into this skills folder instead; the skill goes in
        /// DIR/neno-config. Codex, for one, reads ~/.agents/skills.
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Config { command }) => match command {
            ConfigCommand::Path => config_path(),
            ConfigCommand::Check { file } => config_check(file),
            ConfigCommand::Schema => {
                // Ignore a closed stdout (`neno config schema | head`).
                let _ = writeln!(std::io::stdout(), "{:#}", config::schema());
                ExitCode::SUCCESS
            }
            ConfigCommand::Fonts => {
                let mut out = std::io::stdout().lock();
                for family in Fonts::with_system_fonts().families() {
                    if writeln!(out, "{family}").is_err() {
                        break;
                    }
                }
                ExitCode::SUCCESS
            }
        },
        Some(Command::Skill {
            command: SkillCommand::Install { dir },
        }) => skill_install(dir),
        Some(Command::Licenses) => {
            // Ignore a closed stdout (`neno licenses | head`).
            let _ = std::io::stdout().write_all(licenses::notices().as_bytes());
            ExitCode::SUCCESS
        }
        Some(Command::EmbeddedServer { extract }) => embedded_server(extract),
        None if cli.doctor => doctor::run(),
        None => run(cli.connect, cli.recipe, cli.new_window),
    }
}

/// `neno --connect HOST` (`host`), `neno --recipe NAME` (`recipe`), or
/// the host picker (neither): hands it to the neno already running on
/// this display, else checks what it can without a display and runs the
/// desktop app until its last window closes, starting with the Workspace,
/// else the Local Host, else (`neno --new-window`, `picker`) the host
/// picker. An unknown Recipe is an error that lists the config file's
/// Recipes.
fn run(host: Option<String>, recipe: Option<String>, picker: bool) -> ExitCode {
    if let Some(name) = &recipe {
        let path = match default_config_path() {
            Ok(path) => path,
            Err(code) => return code,
        };
        let live = LiveConfig::load(&path);
        if live.problem().is_none() && live.config().recipe(name).is_none() {
            eprintln!("neno: {}", no_such_recipe(name, Some(live.config())));
            return ExitCode::FAILURE;
        }
    }
    let opening = match &recipe {
        Some(name) => Opening::recipe_from_env(name.clone()),
        None => Opening::from_env(host.clone()),
    };
    let listener = match instance::socket_path() {
        Some(path) => match instance::reach_or_listen(&path, &opening) {
            Ok(Reached::Delivered) => return ExitCode::SUCCESS,
            Ok(Reached::Listening(listener)) => Some(listener),
            Err(error) => {
                // Run anyway, as a process of its own.
                eprintln!(
                    "neno: cannot reach or become the running neno at {}: {error}",
                    path.display()
                );
                None
            }
        },
        // No display: the window can't open, as the app will explain.
        None => None,
    };
    let path = match default_config_path() {
        Ok(path) => path,
        Err(code) => return code,
    };
    // The app reloads it whenever it is saved.
    let live = LiveConfig::load(&path);
    match live.problem() {
        None => {
            for warning in live.warnings() {
                eprintln!("{}", located(&path, warning));
            }
        }
        Some(ConfigError::Invalid { invalid, .. }) => {
            for diagnostic in &invalid.diagnostics {
                eprintln!("{}", located(&path, diagnostic));
            }
            eprintln!("neno: fix the config file first (`neno config check` checks it)");
            return ExitCode::FAILURE;
        }
        Some(error) => {
            eprintln!("neno: {error}");
            return ExitCode::FAILURE;
        }
    }
    let hosts: Vec<Host> = host
        .iter()
        .map(|name| {
            live.config()
                .host(name)
                .cloned()
                .unwrap_or_else(|| Host::alias(name))
        })
        .collect();
    let Some(ssh_config) = SshConfig::for_current_user() else {
        eprintln!("neno: HOME isn't set, so neno can't find ~/.ssh/config or known_hosts");
        return ExitCode::FAILURE;
    };
    let client = match client_release() {
        Ok(client) => client,
        Err(message) => {
            eprintln!("neno: {message}");
            return ExitCode::FAILURE;
        }
    };
    let connector = Connector::Hosts {
        // The Local Host's processes start with neno's environment, and its
        // Sessions' shells from it (`Connection::open_local`).
        local_env: std::env::vars_os().collect(),
        ssh_config: ssh_config.clone(),
        options: Box::new(HostSessionsOptions {
            client,
            install: InstallOptions::default(),
            bridge: BridgeOptions::default(),
            answers: UpdateAnswers::default_path(),
        }),
    };
    for problem in live.theme_problems() {
        for error in &problem.errors {
            eprintln!("{}", theme_located(&problem.path, "error", error));
        }
    }
    let look = Look::from_config(live.config(), live.themes());
    let mut app = Client::new(connector, hosts)
        .with_look(look)
        .with_config(AppConfig::new(live))
        .with_ssh_config(ssh_config);
    if let Some(listener) = listener {
        app = app.with_instance(listener);
    }
    if let Some(name) = recipe {
        app = app.with_recipe(name);
    }
    if picker {
        app = app.with_host_picker();
    }
    if let Some(path) = Workspace::default_path() {
        app = app.with_workspace(path);
    }
    match neno_platform::run(app) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("neno: {error}");
            ExitCode::FAILURE
        }
    }
}

/// This Client's Release: the `neno-server` built into it, which it
/// installs on Hosts, and the oldest one it supports. A development build
/// without one (no `NENO_EMBED_SERVER` at build time) uses the static
/// `neno-server` that `NENO_SERVER_BIN` names, with the Release ID it
/// reports.
fn client_release() -> Result<ClientRelease, String> {
    if let Some(client) = ClientRelease::current() {
        return Ok(client);
    }
    let server = dev_server_release()?;
    ClientRelease::new(server, OLDEST_SUPPORTED_SERVER).map_err(|error| error.to_string())
}

/// The static `neno-server` that `NENO_SERVER_BIN` names.
fn dev_server_release() -> Result<ServerRelease, String> {
    let Some(path) = std::env::var_os("NENO_SERVER_BIN").filter(|path| !path.is_empty()) else {
        return Err(
            "this neno was built without neno-server inside: build it with \
             NENO_EMBED_SERVER=$(cargo xtask build-server), or set NENO_SERVER_BIN to a \
             static neno-server"
                .to_owned(),
        );
    };
    let path = PathBuf::from(path);
    let output = std::process::Command::new(&path)
        .arg("version")
        .output()
        .map_err(|error| format!("cannot run {}: {error}", path.display()))?;
    let release_id = String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("release-id: ").map(str::to_owned))
        .ok_or_else(|| format!("{} version printed no release-id", path.display()))?;
    let binary =
        std::fs::read(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    ServerRelease::from_binary(release_id, binary).map_err(|error| error.to_string())
}

/// `neno embedded-server [--extract FILE]`: what the release checks
/// compare with the release manifest (`cargo xtask package`).
fn embedded_server(extract: Option<PathBuf>) -> ExitCode {
    let Some(server) = ServerRelease::embedded() else {
        eprintln!("neno: this neno was built without neno-server inside (NENO_EMBED_SERVER)");
        return ExitCode::FAILURE;
    };
    let binary = server.binary();
    let inflated_sha256: String = sha2::Sha256::digest(binary)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let description = serde_json::json!({
        "release_id": server.release_id(),
        "size": server.size(),
        "sha256": server.sha256(),
        "inflated_size": binary.len(),
        "inflated_sha256": inflated_sha256,
    });
    println!("{description:#}");
    if let Some(path) = extract {
        use std::os::unix::fs::PermissionsExt;
        let written = std::fs::write(&path, binary)
            .and_then(|()| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)));
        if let Err(error) = written {
            eprintln!("neno: cannot write {}: {error}", path.display());
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

fn config_path() -> ExitCode {
    match default_config_path() {
        Ok(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(code) => code,
    }
}

fn default_config_path() -> Result<PathBuf, ExitCode> {
    config::default_path().ok_or_else(|| {
        eprintln!("neno: neither XDG_CONFIG_HOME nor HOME is set");
        ExitCode::FAILURE
    })
}

fn skill_install(dir: Option<PathBuf>) -> ExitCode {
    let Some(skills_dir) = dir.or_else(skill::claude_code_skills_dir) else {
        eprintln!("neno: HOME isn't set, so name a skills folder with --dir");
        return ExitCode::FAILURE;
    };
    match skill::install(&skills_dir) {
        Ok(skill_dir) => {
            println!(
                "installed the {} skill in {}",
                skill::NAME,
                skill_dir.display()
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!(
                "neno: cannot install the {} skill in {}: {error}",
                skill::NAME,
                skills_dir.display()
            );
            ExitCode::FAILURE
        }
    }
}

/// `neno config check [FILE]`: problems as `FILE:LINE:COLUMN: error: …`,
/// then those of the Theme files in the themes folder next to it as
/// `FILE:LINE: error: …`.
fn config_check(file: Option<PathBuf>) -> ExitCode {
    let given = file.is_some();
    let path = match file.map_or_else(default_config_path, Ok) {
        Ok(path) => path,
        Err(code) => return code,
    };
    let themes = UserThemes::read(config::themes_folder(&path));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound && !given => None,
        Err(error) => {
            eprintln!("neno: cannot read {}: {error}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let mut valid = true;
    let mut problems = 0;
    match &text {
        None => println!("{} doesn't exist: neno uses its defaults", path.display()),
        Some(text) => {
            // Recipes can name the aliases of ~/.ssh/config, `theme` the
            // Themes of the themes folder, and `[font]` the installed font
            // families.
            let context = CheckContext {
                font_families: Some(Fonts::with_system_fonts().families().into_iter().collect()),
                user_themes: themes.names(),
                ..CheckContext::for_current_user()
            };
            let diagnostics = match Config::parse(text, &context) {
                Ok(parsed) => parsed.warnings,
                Err(invalid) => {
                    valid = false;
                    invalid.diagnostics
                }
            };
            for diagnostic in &diagnostics {
                println!("{}", located(&path, diagnostic));
            }
            problems += diagnostics.len();
        }
    }
    // The Theme files' own problems, in file order.
    let mut theme_lines: Vec<(&Path, Option<usize>, String)> = Vec::new();
    for failure in themes.problems() {
        valid = false;
        for error in &failure.errors {
            theme_lines.push((
                &failure.path,
                error.line,
                theme_located(&failure.path, "error", error),
            ));
        }
    }
    for (file, warning) in themes.warnings() {
        theme_lines.push((file, warning.line, theme_located(file, "warning", warning)));
    }
    theme_lines
        .sort_by(|a, b| (a.0, a.1.unwrap_or(usize::MAX)).cmp(&(b.0, b.1.unwrap_or(usize::MAX))));
    for (_, _, line) in &theme_lines {
        println!("{line}");
    }
    problems += theme_lines.len();
    if !valid {
        ExitCode::FAILURE
    } else {
        if problems == 0 && text.is_some() {
            println!("{}: no problems found", path.display());
        }
        ExitCode::SUCCESS
    }
}

/// `FILE:LINE: error: message` for a Theme file's problem (Theme files
/// report lines, not columns).
fn theme_located(path: &Path, severity: &str, diagnostic: &neno_theme::Diagnostic) -> String {
    let place = match diagnostic.line {
        Some(line) => format!("{}:{line}", path.display()),
        None => path.display().to_string(),
    };
    format!("{place}: {severity}: {}", diagnostic.message)
}

/// `FILE:LINE:COLUMN: error: message`, as compilers print it.
fn located(path: &Path, diagnostic: &Diagnostic) -> String {
    let place = match diagnostic.location {
        Some(location) => format!("{}:{}:{}", path.display(), location.line, location.column),
        None => path.display().to_string(),
    };
    format!("{place}: {}: {}", diagnostic.severity, diagnostic.message)
}
