//! Installing `neno-server` on a Host (ADR 0004).
//!
//! [`ensure_installed`] makes sure the Client's own Release is installed in
//! the remote account's home directory, with no root, no SFTP and no
//! internet access on the Host:
//!
//! 1. A small shell probe checks that the login scripts print nothing, finds
//!    the platform and the install directory (`$XDG_DATA_HOME/neno`, or
//!    `~/.local/share/neno`), checks that it is writable and that programs
//!    can run from it, and runs the Release once if it is already there.
//! 2. If the Release is missing (or damaged), the installer takes the
//!    install lock, streams the binary over the channel's stdin into a
//!    private, uniquely named staging directory, checks its size, runs it
//!    once to report its identity and SHA-256 (`neno-server version
//!    --sha256`), compares those here, and only then renames the staging
//!    directory into place next to the other Releases.
//!
//! Installing twice changes nothing; concurrent installs wait for each
//! other through the lock; and the rename is atomic, so an interrupted or
//! corrupt upload is never activated. Every failure is an [`InstallError`]
//! that explains itself. The layout on the Host is described in the notes
//! (`install.md`) and in `install.sh`.

mod error;
mod release;
mod script;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

pub use error::{InstallError, LockOwner, Step};
pub use release::{InvalidRelease, SERVER_ARCH, SERVER_OS, ServerRelease, is_release_id};

use neno_proto::release::compare;

use crate::channel::HostChannels;
use script::Script;

const PROBE: &str = include_str!("probe.sh");
const INSTALL: &str = include_str!("install.sh");

/// Bytes sent per chunk of the upload.
const CHUNK: usize = 256 * 1024;

/// Called with each [`InstallEvent`].
pub type InstallEventHandler = Arc<dyn Fn(&InstallEvent) + Send + Sync>;

/// How to install.
#[derive(Clone)]
pub struct InstallOptions {
    /// How long to wait for another neno's install on the same Host to
    /// finish. Default: 2 minutes.
    pub lock_wait: Duration,
    /// How long any step may go without an answer from the Host (the lock
    /// wait aside). Default: 1 minute.
    pub step_timeout: Duration,
    /// Called as the install makes progress.
    pub on_event: Option<InstallEventHandler>,
}

impl Default for InstallOptions {
    fn default() -> InstallOptions {
        InstallOptions {
            lock_wait: Duration::from_secs(120),
            step_timeout: Duration::from_secs(60),
            on_event: None,
        }
    }
}

impl fmt::Debug for InstallOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstallOptions")
            .field("lock_wait", &self.lock_wait)
            .field("step_timeout", &self.step_timeout)
            .field("on_event", &self.on_event.is_some())
            .finish()
    }
}

impl InstallOptions {
    fn emit(&self, event: InstallEvent) {
        if let Some(on_event) = &self.on_event {
            on_event(&event);
        }
    }
}

/// Progress of an install.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum InstallEvent {
    /// Another neno holds the install lock; waiting for it.
    WaitingForLock(LockOwner),
    /// A lock left behind by an install that died was removed.
    StaleLockRemoved(LockOwner),
    /// Bytes of the binary sent so far.
    Uploading {
        /// Sent so far.
        sent: u64,
        /// The binary's size.
        total: u64,
    },
    /// The Release was verified and renamed into place.
    Activated,
}

/// The installed Release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledRelease {
    /// Its Release ID.
    pub release_id: String,
    /// The install directory on the Host, such as
    /// `/home/me/.local/share/neno`.
    pub root: String,
    /// The absolute path of its `neno-server` on the Host.
    pub server_path: String,
    /// What this call did.
    pub outcome: InstallOutcome,
    /// Every Release installed on the Host, this one included, sorted.
    pub releases: Vec<String>,
    /// Locks left behind by installs that died, which this call removed.
    pub stale_locks_removed: Vec<LockOwner>,
}

/// What [`ensure_installed`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    /// The Release was already installed and intact; nothing changed.
    AlreadyInstalled,
    /// The Release was uploaded and activated.
    Installed,
    /// A damaged copy of the Release was moved aside and replaced.
    Replaced,
}

/// What the probe found on a Host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostProbe {
    /// `uname -s`, such as `Linux`.
    pub os: String,
    /// `uname -m`, such as `x86_64`.
    pub arch: String,
    /// The install directory.
    pub root: String,
    /// KiB available on its file system.
    pub free_kib: Option<u64>,
    /// Whether programs can run from it.
    pub exec: ExecCheck,
    /// The asked-for Release's report about itself, if it is installed.
    pub release: Option<ReleaseReport>,
    /// Every installed Release, sorted.
    pub installed: Vec<String>,
}

/// Whether programs can run from a directory on the Host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecCheck {
    /// They can.
    Allowed,
    /// Its file system, mounted at `mount_point`, is mounted `noexec`.
    NoExec {
        /// The mount point.
        mount_point: String,
    },
    /// Something else refuses, such as a security policy.
    Refused {
        /// The mount point of its file system.
        mount_point: String,
    },
}

/// What a `neno-server` printed when run as `version --sha256`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReleaseReport {
    /// Its `key: value` lines, in order.
    pub fields: Vec<(String, String)>,
    /// Anything else it printed, such as an error.
    pub other: Vec<String>,
    /// Its exit status (as the shell reports it: 126 = could not run).
    pub exit_status: Option<i32>,
    /// Why it could not run, when it couldn't.
    pub exec: Option<ExecCheck>,
}

impl ReleaseReport {
    /// The value of the `key` line.
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn push_line(&mut self, line: &str) {
        match line.split_once(": ") {
            Some((key, value)) if !key.contains(' ') => {
                self.fields.push((key.to_owned(), value.to_owned()))
            }
            _ if line.is_empty() => {}
            _ => self.other.push(line.to_owned()),
        }
    }
}

/// Makes sure `release` is installed on the Host behind `channels`,
/// installing it if needed. See the [module docs](self).
pub async fn ensure_installed(
    channels: &dyn HostChannels,
    release: &ServerRelease,
    options: &InstallOptions,
) -> Result<InstalledRelease, InstallError> {
    let probe = probe(channels, release.release_id(), options).await?;
    ensure_installed_after(channels, release, options, probe).await
}

/// [`ensure_installed`], given what [`probe`] just found when asked about
/// `release`, which saves a channel when the Release is already installed.
pub async fn ensure_installed_after(
    channels: &dyn HostChannels,
    release: &ServerRelease,
    options: &InstallOptions,
    probe: HostProbe,
) -> Result<InstalledRelease, InstallError> {
    if probe.os != SERVER_OS || probe.arch != SERVER_ARCH {
        return Err(InstallError::UnsupportedPlatform {
            os: probe.os,
            arch: probe.arch,
        });
    }
    check_exec(&probe.exec, &probe.root)?;
    let mut mode = Mode::Install;
    if let Some(report) = &probe.release {
        if verify(report, release, &probe.root).is_ok() {
            return Ok(installed(
                &probe,
                release,
                InstallOutcome::AlreadyInstalled,
                Vec::new(),
            ));
        }
        mode = Mode::Replace;
    }
    if let Some(free) = probe.free_kib
        && free.saturating_mul(1024) < release.size()
    {
        return Err(InstallError::DiskFull {
            root: probe.root,
            available_kib: Some(free),
            needed: release.size(),
        });
    }

    let mut stale = Vec::new();
    let mut outcome =
        run_installer(channels, release, mode, &probe.root, options, &mut stale).await?;
    if outcome == Installer::FoundBad {
        // Another Client installed a copy we don't trust; replace it.
        mode = Mode::Replace;
        outcome = run_installer(channels, release, mode, &probe.root, options, &mut stale).await?;
    }
    let outcome = match outcome {
        Installer::Activated => {
            if mode == Mode::Replace {
                InstallOutcome::Replaced
            } else {
                InstallOutcome::Installed
            }
        }
        Installer::FoundGood => InstallOutcome::AlreadyInstalled,
        Installer::FoundBad | Installer::LostRace => {
            // Someone else's copy is in place: trust it only once verified.
            let again = probe_release(channels, release, options).await?;
            return Ok(installed(
                &again,
                release,
                InstallOutcome::AlreadyInstalled,
                stale,
            ));
        }
    };
    let mut done = installed(&probe, release, outcome, stale);
    with_release(&mut done.releases, release.release_id());
    Ok(done)
}

/// Probes the Host behind `channels`: its platform, the install
/// directory, and the installed Releases, running `release_id` once if it
/// is installed. Fails when the login scripts print text, and when the
/// install directory can't be created.
pub async fn probe(
    channels: &dyn HostChannels,
    release_id: &str,
    options: &InstallOptions,
) -> Result<HostProbe, InstallError> {
    if !is_release_id(release_id) {
        return Err(InstallError::Protocol {
            step: Step::Probe,
            detail: format!("{release_id:?} is not a Release ID"),
        });
    }
    let mut script = Script::start(channels, Step::Probe, PROBE, &[release_id]).await?;
    let mut lines = Vec::new();
    while let Some(line) = script.line(options.step_timeout).await? {
        lines.push(line);
    }
    let report = Lines::new(&lines);
    if let Some(error) = report.error(Step::Probe, &report.root(), 0, options) {
        return Err(error);
    }
    if report.get("end").is_none() {
        return Err(InstallError::ScriptFailed {
            step: Step::Probe,
            exit_status: script.exit_status(),
            output: script.stderr(),
        });
    }
    let mut installed: Vec<String> = report.all("installed").map(str::to_owned).collect();
    installed.sort_by(|a, b| compare(a, b));
    Ok(HostProbe {
        os: report.get("os").unwrap_or_default().to_owned(),
        arch: report.get("arch").unwrap_or_default().to_owned(),
        root: report.root(),
        free_kib: report.get("free-kib").and_then(|kib| kib.parse().ok()),
        exec: report
            .all("exec")
            .next()
            .map_or(ExecCheck::Allowed, exec_check),
        release: lines
            .iter()
            .position(|line| line == "release present")
            .map(|at| Lines::new(&lines[at..]).identity()),
        installed,
    })
}

/// Probes again and verifies the Release someone else installed.
async fn probe_release(
    channels: &dyn HostChannels,
    release: &ServerRelease,
    options: &InstallOptions,
) -> Result<HostProbe, InstallError> {
    let probe = probe(channels, release.release_id(), options).await?;
    match &probe.release {
        Some(report) => verify_theirs(report, release, &probe.root)?,
        None => {
            return Err(InstallError::Protocol {
                step: Step::Probe,
                detail: "the Release vanished right after it was installed".to_owned(),
            });
        }
    }
    Ok(probe)
}

/// Adds `release_id` to `installed`, a Host's Release IDs in
/// [`compare`] order, unless it is there already.
pub fn with_release(installed: &mut Vec<String>, release_id: &str) {
    if let Err(at) = installed.binary_search_by(|id| compare(id, release_id)) {
        installed.insert(at, release_id.to_owned());
    }
}

fn installed(
    probe: &HostProbe,
    release: &ServerRelease,
    outcome: InstallOutcome,
    stale_locks_removed: Vec<LockOwner>,
) -> InstalledRelease {
    InstalledRelease {
        release_id: release.release_id().to_owned(),
        root: probe.root.clone(),
        server_path: format!(
            "{}/releases/{}/neno-server",
            probe.root,
            release.release_id()
        ),
        outcome,
        releases: probe.installed.clone(),
        stale_locks_removed,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Install,
    Replace,
}

/// How the installer script ended (its failures are errors).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Installer {
    /// It uploaded, verified and activated the Release.
    Activated,
    /// It found the Release installed (by another Client) and intact.
    FoundGood,
    /// It found the Release installed but not intact.
    FoundBad,
    /// Someone else activated the Release first.
    LostRace,
}

async fn run_installer(
    channels: &dyn HostChannels,
    release: &ServerRelease,
    mode: Mode,
    root: &str,
    options: &InstallOptions,
    stale: &mut Vec<LockOwner>,
) -> Result<Installer, InstallError> {
    let size = release.size().to_string();
    let wait = options.lock_wait.as_secs().to_string();
    let mode_word = match mode {
        Mode::Install => "install",
        Mode::Replace => "replace",
    };
    let mut script = Script::start(
        channels,
        Step::Install,
        INSTALL,
        &[release.release_id(), &size, &wait, mode_word],
    )
    .await?;
    let mut lines = Vec::new();
    let mut timeout = options.step_timeout;
    let mut staged = false;
    let mut rejected = None;
    let mut ended = None;
    while let Some(line) = script.line(timeout).await? {
        let (key, value) = split(&line);
        match key {
            "lock-wait" => {
                options.emit(InstallEvent::WaitingForLock(LockOwner::parse(value)));
                timeout = options.lock_wait + options.step_timeout;
            }
            "lock-stale" => {
                let owner = LockOwner::parse(value);
                options.emit(InstallEvent::StaleLockRemoved(owner.clone()));
                stale.push(owner);
            }
            "send" => {
                timeout = options.step_timeout;
                staged = true;
                let total = release.size();
                script
                    .upload(release.binary(), CHUNK, options.step_timeout, |sent| {
                        options.emit(InstallEvent::Uploading { sent, total })
                    })
                    .await?;
            }
            "received" => {
                let received = value.parse().unwrap_or(0);
                if received != release.size() {
                    return Err(InstallError::UploadIncomplete {
                        expected: release.size(),
                        received,
                    });
                }
            }
            "identity-status" => {
                lines.push(line.clone());
                let report = Lines::new(&lines).identity();
                let verdict = verify(&report, release, root);
                if staged {
                    let answer: &[u8] = if verdict.is_ok() {
                        b"activate\n"
                    } else {
                        b"abort\n"
                    };
                    script.send(answer).await?;
                    rejected = verdict.err();
                } else {
                    ended = Some(if verdict.is_ok() {
                        Installer::FoundGood
                    } else {
                        Installer::FoundBad
                    });
                }
                lines.clear();
                continue;
            }
            "activated" => {
                options.emit(InstallEvent::Activated);
                ended = Some(Installer::Activated);
            }
            "exists" => ended = Some(Installer::LostRace),
            _ => {}
        }
        lines.push(line);
    }
    if let Some(error) = rejected {
        return Err(error);
    }
    if let Some(error) = Lines::new(&lines).error(Step::Install, root, release.size(), options) {
        return Err(error);
    }
    ended.ok_or_else(|| InstallError::ScriptFailed {
        step: Step::Install,
        exit_status: script.exit_status(),
        output: script.stderr(),
    })
}

/// Checks a Release's report about itself against what was sent.
fn verify(report: &ReleaseReport, release: &ServerRelease, root: &str) -> Result<(), InstallError> {
    if report.exit_status != Some(0) {
        if let Some(exec) = &report.exec {
            check_exec(exec, root)?;
        }
        return Err(InstallError::ServerFailed {
            status: report
                .exit_status
                .map_or_else(|| "unknown".to_owned(), |s| s.to_string()),
            output: report.other.join("\n"),
        });
    }
    let reported = report.field("sha256").unwrap_or_default();
    if reported != release.sha256() {
        return Err(InstallError::DigestMismatch {
            expected: release.sha256().to_owned(),
            reported: reported.to_owned(),
        });
    }
    let reported = report.field("release-id").unwrap_or_default();
    if reported != release.release_id() {
        return Err(InstallError::WrongRelease {
            expected: release.release_id().to_owned(),
            reported: reported.to_owned(),
        });
    }
    Ok(())
}

/// [`verify`] for a copy another Client installed: a different digest
/// there is that Client's build of the same Release ID, not a corrupt
/// upload of ours.
fn verify_theirs(
    report: &ReleaseReport,
    release: &ServerRelease,
    root: &str,
) -> Result<(), InstallError> {
    verify(report, release, root).map_err(|error| match error {
        InstallError::DigestMismatch { expected, reported } => InstallError::OtherBuild {
            release_id: release.release_id().to_owned(),
            expected,
            reported,
        },
        error => error,
    })
}

fn check_exec(exec: &ExecCheck, root: &str) -> Result<(), InstallError> {
    match exec {
        ExecCheck::Allowed => Ok(()),
        ExecCheck::NoExec { mount_point } => Err(InstallError::NoExec {
            root: root.to_owned(),
            mount_point: mount_point.clone(),
        }),
        ExecCheck::Refused { mount_point } => Err(InstallError::ExecRefused {
            root: root.to_owned(),
            mount_point: mount_point.clone(),
        }),
    }
}

fn exec_check(value: &str) -> ExecCheck {
    let (verdict, mount_point) = split(value);
    match verdict {
        "noexec" => ExecCheck::NoExec {
            mount_point: mount_point.to_owned(),
        },
        "refused" => ExecCheck::Refused {
            mount_point: mount_point.to_owned(),
        },
        _ => ExecCheck::Allowed,
    }
}

/// `word value` → (`word`, `value`).
fn split(line: &str) -> (&str, &str) {
    line.split_once(' ').unwrap_or((line, ""))
}

/// A script's output lines.
struct Lines<'a> {
    lines: Vec<(&'a str, &'a str)>,
}

impl<'a> Lines<'a> {
    fn new(lines: &'a [String]) -> Lines<'a> {
        Lines {
            lines: lines.iter().map(|line| split(line)).collect(),
        }
    }

    fn get(&self, key: &str) -> Option<&'a str> {
        self.all(key).next()
    }

    fn all(&self, key: &str) -> impl Iterator<Item = &'a str> {
        self.lines
            .iter()
            .filter(move |(k, _)| *k == key)
            .map(|(_, v)| *v)
    }

    fn root(&self) -> String {
        self.get("root").unwrap_or_default().to_owned()
    }

    /// The `identity …` lines and what followed them.
    fn identity(&self) -> ReleaseReport {
        let mut report = ReleaseReport::default();
        for (key, value) in &self.lines {
            match *key {
                "identity" => report.push_line(value),
                "identity-status" => report.exit_status = value.parse().ok(),
                "exec" => report.exec = Some(exec_check(value)),
                _ => {}
            }
        }
        report
    }

    /// The failure a script reported, if it reported one.
    fn error(
        &self,
        step: Step,
        root: &str,
        needed: u64,
        options: &InstallOptions,
    ) -> Option<InstallError> {
        let kind = self.get("error")?;
        let field = |key| self.get(key).unwrap_or_default().to_owned();
        let root = root.to_owned();
        Some(match kind {
            "home" => InstallError::NoHome {
                detail: field("error-detail"),
            },
            "read-only" => InstallError::ReadOnly {
                root,
                at: field("error-at"),
            },
            "no-space" => InstallError::DiskFull {
                root,
                available_kib: self.get("error-free-kib").and_then(|kib| kib.parse().ok()),
                needed,
            },
            "permission" => InstallError::PermissionDenied {
                path: field("error-path"),
                at: field("error-at"),
                owner: field("error-owner"),
            },
            "lock-busy" => InstallError::InstallBusy {
                lock: field("error-path"),
                owner: LockOwner::parse(&field("error-owner")),
                waited: options.lock_wait,
            },
            "lock-elsewhere" => InstallError::StaleLock {
                lock: field("error-path"),
                owner: LockOwner::parse(&field("error-owner")),
            },
            "write" => InstallError::WriteFailed {
                path: field("error-path"),
                detail: field("error-detail"),
            },
            other => InstallError::Protocol {
                step,
                detail: format!("unknown error {other:?}"),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_release_joins_the_installed_ones_in_release_order() {
        let mut installed = vec!["0.9.0".to_owned(), "0.10.0".to_owned()];
        super::with_release(&mut installed, "0.2.0");
        super::with_release(&mut installed, "0.10.0");
        super::with_release(&mut installed, "0.11.0-rc.1");
        assert_eq!(installed, ["0.2.0", "0.9.0", "0.10.0", "0.11.0-rc.1"]);
    }

    use super::*;

    fn report(sha256: &str, release_id: &str) -> ReleaseReport {
        ReleaseReport {
            fields: vec![
                ("release-id".to_owned(), release_id.to_owned()),
                ("sha256".to_owned(), sha256.to_owned()),
            ],
            other: Vec::new(),
            exit_status: Some(0),
            exec: None,
        }
    }

    #[test]
    fn another_clients_build_of_the_release_is_not_called_corrupt() {
        let release = ServerRelease::from_binary("1.0.0", b"ours".to_vec()).unwrap();
        let theirs = report(&"ab".repeat(32), "1.0.0");
        let error = verify_theirs(&theirs, &release, "/home/u/.local/share/neno").unwrap_err();
        let message = error.to_string();
        assert!(
            matches!(error, InstallError::OtherBuild { .. }),
            "{error:?}"
        );
        assert!(!message.contains("corrupt"), "{message}");
        assert!(
            message.contains("another build of neno-server 1.0.0"),
            "{message}"
        );
        // Our own copy that comes back different is still a corrupt upload.
        let error = verify(&theirs, &release, "/home/u/.local/share/neno").unwrap_err();
        assert!(
            matches!(error, InstallError::DigestMismatch { .. }),
            "{error:?}"
        );
    }
}
