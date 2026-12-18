//! `neno --doctor`: why the Client might not work on this computer, each
//! problem explained. It needs no display server (spec, story 123), so it
//! runs over SSH too, and loading the display libraries to check them is
//! all it does with them (ADR 0010).
//!
//! The checks, by the name each finding carries: `release` (this neno and
//! the `neno-server` it installs on Hosts), `display` (a Wayland or X11
//! display to open windows on), `libraries` (each display library winit
//! and softbuffer load at run time, found or missing), `config` (the
//! config file) and `ssh-agent`. Hosts have their own doctor:
//! `neno-server doctor`.

use std::env;
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use neno_client_core::config::{self, CheckContext, ConfigError};
use neno_client_core::diagnostics::{Finding, Severity};
use neno_client_core::install::ServerRelease;
use neno_platform::{Backend, DisplayLibrary, display_libraries, usable_backends};

/// Runs `neno --doctor`: prints the findings, and exits 1 if any is an
/// error.
pub fn run() -> ExitCode {
    let mut findings = vec![release()];
    findings.extend(display());
    findings.extend(libraries());
    findings.push(config_file());
    findings.push(ssh_agent());
    let _ = write!(io::stdout(), "{}", report(&findings));
    if findings
        .iter()
        .any(|finding| finding.severity == Severity::Error)
    {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn finding(check: &str, severity: Severity, summary: impl Into<String>) -> Finding {
    Finding {
        check: check.to_owned(),
        severity,
        summary: summary.into(),
        explanation: String::new(),
    }
}

fn explained(mut finding: Finding, explanation: impl Into<String>) -> Finding {
    finding.explanation = explanation.into();
    finding
}

/// `release`: this neno, and the `neno-server` it installs on Hosts.
fn release() -> Finding {
    let id = neno_client_core::RELEASE_ID;
    if let Some(server) = ServerRelease::embedded() {
        return finding(
            "release",
            Severity::Ok,
            format!(
                "neno {id}, with neno-server {} built in",
                server.release_id()
            ),
        );
    }
    match env::var_os("NENO_SERVER_BIN").filter(|path| !path.is_empty()) {
        Some(path) if Path::new(&path).is_file() => finding(
            "release",
            Severity::Ok,
            format!(
                "neno {id}, a development build: Hosts get the neno-server in NENO_SERVER_BIN ({})",
                Path::new(&path).display()
            ),
        ),
        Some(path) => explained(
            finding(
                "release",
                Severity::Error,
                format!(
                    "neno {id}: NENO_SERVER_BIN names {}, which isn't a file",
                    Path::new(&path).display()
                ),
            ),
            "This development build has no neno-server inside, so it installs the one \
             NENO_SERVER_BIN names on Hosts. Point it at a static neno-server (cargo xtask \
             build-server prints where one is).",
        ),
        None => explained(
            finding(
                "release",
                Severity::Error,
                format!("neno {id} has no neno-server built in"),
            ),
            "It can't install neno-server on Hosts, so it can't open Sessions. Build neno \
             with NENO_EMBED_SERVER=$(cargo xtask build-server), or set NENO_SERVER_BIN to a \
             static neno-server.",
        ),
    }
}

/// `display`: the display servers the environment names.
fn display() -> Vec<Finding> {
    let wayland = env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty());
    let x11 = env::var("DISPLAY").ok().filter(|name| !name.is_empty());
    let mut findings = Vec::new();
    if let Some(name) = wayland {
        let name = PathBuf::from(name);
        let socket = if name.is_absolute() {
            Some(name.clone())
        } else {
            env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join(&name))
        };
        findings.push(match socket {
            Some(socket) if is_socket(&socket) => finding(
                "display",
                Severity::Ok,
                format!("Wayland display at {}", socket.display()),
            ),
            socket => explained(
                finding(
                    "display",
                    Severity::Warning,
                    format!(
                        "WAYLAND_DISPLAY is {}, but {} isn't there",
                        name.display(),
                        socket.map_or_else(
                            || "XDG_RUNTIME_DIR isn't set, so its socket".to_owned(),
                            |socket| socket.display().to_string()
                        )
                    ),
                ),
                "neno can't reach the Wayland compositor through it, and tries X11 \
                 (DISPLAY) instead, if it is set.",
            ),
        });
    }
    if let Some(name) = x11 {
        findings.push(x11_display(&name));
    }
    if findings.is_empty() {
        findings.push(explained(
            finding(
                "display",
                Severity::Warning,
                "no display server: WAYLAND_DISPLAY and DISPLAY aren't set",
            ),
            "neno opens its windows on a Wayland or X11 desktop, and this environment has \
             neither (an SSH login, say). Run neno on the desktop you sit at; \
             neno --version, neno --doctor and neno config work anywhere.",
        ));
    }
    findings
}

/// An X11 `DISPLAY`: `:N` and `unix:N` are local sockets in
/// `/tmp/.X11-unix`; `host:N` is reached over the network.
fn x11_display(name: &str) -> Finding {
    let (host, rest) = name.rsplit_once(':').unwrap_or(("", name));
    let number = rest.split('.').next().unwrap_or_default();
    if !(host.is_empty() || host == "unix") {
        return finding(
            "display",
            Severity::Ok,
            format!("X11 display {name}, over the network"),
        );
    }
    let socket = PathBuf::from(format!("/tmp/.X11-unix/X{number}"));
    if is_socket(&socket) {
        finding(
            "display",
            Severity::Ok,
            format!("X11 display {name} at {}", socket.display()),
        )
    } else {
        explained(
            finding(
                "display",
                Severity::Warning,
                format!("DISPLAY is {name}, but {} isn't there", socket.display()),
            ),
            "The X server may be gone, or listen only on an abstract socket; if neno \
             can't open a window, check that the desktop session is running.",
        )
    }
}

fn is_socket(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket())
}

/// `libraries`: every display library, found or missing.
fn libraries() -> Vec<Finding> {
    let libraries = display_libraries();
    let usable = usable_backends(&libraries);
    libraries
        .iter()
        .map(|library| {
            let summary = format!(
                "{} for {}: {}",
                library.name,
                backends(library.needed_by),
                if library.found { "found" } else { "missing" }
            );
            if library.found {
                return finding("libraries", Severity::Ok, summary);
            }
            let severity = if usable.is_empty() {
                Severity::Error
            } else {
                Severity::Warning
            };
            let mut explanation = format!(
                "neno loads it when it opens a window on {}. {}",
                backends(library.needed_by),
                install_hint(library)
            );
            if !usable.is_empty() {
                let _ = write!(explanation, " neno can still use {}.", backends(&usable));
            }
            explained(finding("libraries", severity, summary), explanation)
        })
        .collect()
}

fn backends(backends: &[Backend]) -> String {
    let names: Vec<String> = backends.iter().map(Backend::to_string).collect();
    names.join(" and ")
}

/// Which package has the library, on the distributions neno is built for.
fn install_hint(library: &DisplayLibrary) -> String {
    let (rpm, deb) = match library.name {
        "libwayland-client.so.0" => ("libwayland-client", "libwayland-client0"),
        "libxkbcommon.so.0" => ("libxkbcommon", "libxkbcommon0"),
        "libX11.so.6" => ("libX11", "libx11-6"),
        "libX11-xcb.so.1" => ("libX11-xcb", "libx11-xcb1"),
        "libXi.so.6" => ("libXi", "libxi6"),
        "libXfixes.so.3" => ("libXfixes", "libxfixes3"),
        "libxcb.so.1" => ("libxcb", "libxcb1"),
        "libxkbcommon-x11.so.0" => ("libxkbcommon-x11", "libxkbcommon-x11-0"),
        other => return format!("Install the package that has {other}."),
    };
    format!(
        "Install it: dnf install {rpm} (AlmaLinux, Fedora, RHEL) or apt install {deb} \
         (Debian, Ubuntu). Desktops have it already."
    )
}

/// `config`: the config file, checked as `neno config check` does.
fn config_file() -> Finding {
    let Some(path) = config::default_path() else {
        return explained(
            finding(
                "config",
                Severity::Warning,
                "neither XDG_CONFIG_HOME nor HOME is set",
            ),
            "neno can't find its config file, known_hosts or ~/.ssh/config without them.",
        );
    };
    if !path.exists() {
        return finding(
            "config",
            Severity::Ok,
            format!("{} doesn't exist: neno uses its defaults", path.display()),
        );
    }
    match config::load(&path, &CheckContext::for_config_file(&path)) {
        Ok(parsed) if parsed.warnings.is_empty() => finding(
            "config",
            Severity::Ok,
            format!("{}: no problems found", path.display()),
        ),
        Ok(parsed) => explained(
            finding(
                "config",
                Severity::Warning,
                format!("{}: {} warning(s)", path.display(), parsed.warnings.len()),
            ),
            "neno config check lists them, each with its line.",
        ),
        Err(ConfigError::Invalid { invalid, .. }) => explained(
            finding(
                "config",
                Severity::Error,
                format!("{}: {} error(s)", path.display(), invalid.errors().count()),
            ),
            "neno won't open windows until they are fixed. neno config check lists them, \
             each with its line.",
        ),
        Err(error) => finding("config", Severity::Error, error.to_string()),
    }
}

/// `ssh-agent`: where keys come from.
fn ssh_agent() -> Finding {
    match env::var_os("SSH_AUTH_SOCK").filter(|path| !path.is_empty()) {
        None => finding(
            "ssh-agent",
            Severity::Ok,
            "no ssh-agent (SSH_AUTH_SOCK isn't set): neno logs in with your key files",
        ),
        Some(path) if is_socket(Path::new(&path)) => finding(
            "ssh-agent",
            Severity::Ok,
            format!("ssh-agent at {}", Path::new(&path).display()),
        ),
        Some(path) => explained(
            finding(
                "ssh-agent",
                Severity::Warning,
                format!(
                    "SSH_AUTH_SOCK names {}, which isn't there",
                    Path::new(&path).display()
                ),
            ),
            "neno can't ask the agent for keys, so it logs in with key files only.",
        ),
    }
}

/// The width explanations are wrapped to, indent included.
const WIDTH: usize = 80;

/// How far explanations are indented.
const INDENT: &str = "    ";

/// One `severity: summary` line per finding, and under each problem its
/// explanation, indented and wrapped (as `neno-server doctor` prints).
fn report(findings: &[Finding]) -> String {
    let mut out = format!("neno {} doctor\n\n", neno_client_core::RELEASE_ID);
    for finding in findings {
        let line = format!("{}: {}", severity(finding.severity), finding.summary);
        for (i, line) in wrap(&line, WIDTH).into_iter().enumerate() {
            let indent = if i == 0 { "" } else { INDENT };
            let _ = writeln!(out, "{indent}{line}");
        }
        if finding.severity != Severity::Ok {
            for line in wrap(&finding.explanation, WIDTH - INDENT.len()) {
                let _ = writeln!(out, "{INDENT}{line}");
            }
        }
    }
    let count = |wanted| {
        findings
            .iter()
            .filter(|finding| finding.severity == wanted)
            .count()
    };
    let (errors, warnings) = (count(Severity::Error), count(Severity::Warning));
    out.push('\n');
    if errors + warnings == 0 {
        out.push_str("No problems found.\n");
    } else {
        let plural = |n: usize, word: &str| match n {
            1 => format!("1 {word}"),
            n => format!("{n} {word}s"),
        };
        let _ = writeln!(
            out,
            "{} and {}.",
            plural(errors, "error"),
            plural(warnings, "warning")
        );
    }
    out
}

fn severity(severity: Severity) -> &'static str {
    match severity {
        Severity::Ok => "ok",
        Severity::Warning => "warning",
        Severity::Error => "error",
        _ => "note",
    }
}

/// Splits `text` into lines of at most `width` characters, at spaces. A
/// word longer than that gets a line of its own.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
