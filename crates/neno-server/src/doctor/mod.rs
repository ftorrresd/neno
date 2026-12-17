//! `neno-server doctor`: why neno might not work on this machine, each
//! problem with an explanation of what it breaks and what to do about it.
//!
//! The checks, by the name each [`Finding`] carries (stable: Clients and
//! tests match on them):
//!
//! - `home`, `install`, `storage` ([`storage`]): a home directory that is
//!   missing, a filesystem that doesn't let neno-server run from its
//!   install folder (noexec), and read-only or full filesystems where neno
//!   keeps its Releases, Sessions' saved screens and Drops.
//! - `runtime-dir` ([`runtime`]): a missing or unusable `XDG_RUNTIME_DIR`,
//!   and where Sessions' sockets go instead.
//! - `logout`, `pam` ([`logout`]): host policies that end a user's
//!   processes at logout: systemd-logind's `KillUserProcesses`, and PAM
//!   session modules known to do it. neno can't prevent them; it can only
//!   say so (spec, "Out of Scope").
//! - `sessions` ([`interrupted`]): Sessions whose worker stopped while the
//!   Host kept running, which is what such a policy does to them.
//!
//! The bridge answers a Client's `Diagnose` request with the same findings
//! (see `crate::bridge`), so a Client can explain a Session that didn't
//! survive a logout. Nothing here holds terminal contents or secrets: only
//! paths, sizes, settings and Session IDs and names.

mod interrupted;
mod logout;
mod runtime;
mod storage;
mod text;

use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use serde::Serialize;

use crate::layout::{Layout, xdg_dir};
use crate::release::ReleaseIdentity;

/// How bad a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Checked, and fine.
    Ok,
    /// Something neno works around, or that may cause trouble.
    Warning,
    /// Something that stops neno from working as it should.
    Error,
}

impl Severity {
    /// The word the report uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Ok => "ok",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

/// One thing the doctor found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// Which check found it: `home`, `install`, `storage`, `runtime-dir`,
    /// `logout`, `pam` or `sessions`.
    pub check: &'static str,
    /// How bad it is.
    pub severity: Severity,
    /// One line saying what was found.
    pub summary: String,
    /// What it means for neno, and what to do about it. May be empty for
    /// [`Severity::Ok`].
    pub explanation: String,
}

impl Finding {
    fn new(check: &'static str, severity: Severity, summary: impl Into<String>) -> Finding {
        Finding {
            check,
            severity,
            summary: summary.into(),
            explanation: String::new(),
        }
    }

    fn ok(check: &'static str, summary: impl Into<String>) -> Finding {
        Finding::new(check, Severity::Ok, summary)
    }

    fn warning(check: &'static str, summary: impl Into<String>) -> Finding {
        Finding::new(check, Severity::Warning, summary)
    }

    fn error(check: &'static str, summary: impl Into<String>) -> Finding {
        Finding::new(check, Severity::Error, summary)
    }

    fn explained(mut self, explanation: impl Into<String>) -> Finding {
        self.explanation = explanation.into();
        self
    }
}

/// What the checks look at: the user and the environment neno-server runs
/// in, as a Session's worker would see it.
#[derive(Clone, Debug)]
struct Context {
    /// `HOME`, if absolute.
    home: Option<PathBuf>,
    /// `XDG_DATA_HOME` or `~/.local/share`: Releases go in its `neno`.
    data_home: Option<PathBuf>,
    /// `XDG_STATE_HOME` or `~/.local/state`: Sessions' saved state.
    state_home: Option<PathBuf>,
    /// `XDG_CACHE_HOME` or `~/.cache`: Drops.
    cache_home: Option<PathBuf>,
    /// `XDG_RUNTIME_DIR` exactly as set, if it is.
    runtime_dir: Option<OsString>,
    /// The user's ID.
    uid: u32,
    /// The user's name, if known.
    user: Option<String>,
}

impl Context {
    fn from_env() -> Context {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute());
        let under_home = |name: &str, default: &str| {
            xdg_dir(name).or_else(|| home.as_ref().map(|home| home.join(default)))
        };
        Context {
            data_home: under_home("XDG_DATA_HOME", ".local/share"),
            state_home: under_home("XDG_STATE_HOME", ".local/state"),
            cache_home: under_home("XDG_CACHE_HOME", ".cache"),
            home,
            runtime_dir: env::var_os("XDG_RUNTIME_DIR"),
            uid: rustix::process::getuid().as_raw(),
            user: ["USER", "LOGNAME"]
                .into_iter()
                .find_map(|name| env::var(name).ok().filter(|user| !user.is_empty())),
        }
    }
}

/// Runs every check, in the order the report shows them.
pub fn diagnose() -> Vec<Finding> {
    let context = Context::from_env();
    let mut findings = storage::check(&context);
    findings.extend(runtime::check(&context));
    findings.extend(logout::check(&context));
    // Without a layout, `home` already says why.
    if let Ok(layout) = Layout::from_env() {
        findings.extend(interrupted::check(&layout));
    }
    findings
}

/// What `doctor --json` prints.
#[derive(Serialize)]
struct Report<'a> {
    release_id: &'a str,
    findings: &'a [Finding],
}

/// Runs `neno-server doctor`: prints the findings, and exits 1 if any is an
/// error.
pub fn run(json: bool) -> ExitCode {
    let findings = diagnose();
    let release = ReleaseIdentity::current();
    let printed = if json {
        let report = Report {
            release_id: release.release_id,
            findings: &findings,
        };
        serde_json::to_string_pretty(&report)
            .map_err(io::Error::other)
            .and_then(|json| writeln!(io::stdout(), "{json}"))
    } else {
        write!(
            io::stdout(),
            "{}",
            text::report(release.release_id, &findings)
        )
    };
    // A closed stdout (`doctor | head`) is not a finding.
    let _ = printed;
    if findings
        .iter()
        .any(|finding| finding.severity == Severity::Error)
    {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
