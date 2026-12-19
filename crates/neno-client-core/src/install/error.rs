//! Why installing `neno-server` failed, in words a user can act on.

use std::fmt;
use std::time::Duration;

use crate::channel::ChannelError;

/// The step of an install that a script runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Probing the Host.
    Probe,
    /// Uploading, verifying and activating the Release.
    Install,
}

impl Step {
    /// The name the script runs under (its `$0`).
    pub(crate) fn script_name(self) -> &'static str {
        match self {
            Step::Probe => "neno-probe",
            Step::Install => "neno-install",
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Step::Probe => "probe",
            Step::Install => "install",
        })
    }
}

/// Who holds the install lock on a Host, as its lock says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockOwner {
    /// The machine it was taken on (`/etc/machine-id`, or `host-<name>`).
    pub machine: String,
    /// That machine's host name.
    pub host: String,
    /// The process holding it.
    pub pid: Option<u32>,
    /// How long ago it was taken, by the Host's clock.
    pub age: Duration,
}

impl LockOwner {
    /// Reads `age=SECONDS neno-install-lock machine=… host=… pid=…`.
    pub(crate) fn parse(text: &str) -> LockOwner {
        let field = |key: &str| {
            text.split_whitespace()
                .find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
                .unwrap_or_default()
                .to_owned()
        };
        LockOwner {
            machine: field("machine"),
            host: field("host"),
            pid: field("pid").parse().ok(),
            age: Duration::from_secs(field("age").parse().unwrap_or(0)),
        }
    }
}

impl fmt::Display for LockOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.pid {
            Some(pid) => write!(f, "process {pid} on {}", self.host)?,
            None => write!(f, "a process on {}", self.host)?,
        }
        write!(f, ", taken {} ago", minutes(self.age))
    }
}

fn minutes(age: Duration) -> String {
    match age.as_secs() {
        s if s < 120 => format!("{s} s"),
        s if s < 7200 => format!("{} min", s / 60),
        s => format!("{} h", s / 3600),
    }
}

/// Why `neno-server` couldn't be installed on a Host. Each failure says
/// what is wrong and what to do about it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InstallError {
    /// The user's login scripts print text on stdout even for commands run
    /// over SSH, which would corrupt neno's protocol.
    #[error(
        "the login scripts on this Host print text even when neno runs a command over SSH: {output:?}. \
         neno-server talks to neno through that output, so this text would break every connection. \
         Make your shell's startup files (such as ~/.bashrc or ~/.zshenv) print only in interactive \
         shells; in bash, put `[[ $- == *i* ]] || return` above anything that prints"
    )]
    NoisyLoginScripts {
        /// What they printed (as text, at most 64 KiB).
        output: String,
    },
    /// The Host isn't a platform `neno-server` is built for.
    #[error(
        "this Host runs {os} on {arch}, but neno-server is only available for {} on {}",
        super::SERVER_OS,
        super::SERVER_ARCH
    )]
    UnsupportedPlatform {
        /// `uname -s`.
        os: String,
        /// `uname -m`.
        arch: String,
    },
    /// `HOME` is unusable, so there is nowhere to install.
    #[error("neno cannot find where to install neno-server on this Host: {detail}")]
    NoHome {
        /// What is wrong with it.
        detail: String,
    },
    /// The install directory is on a read-only file system.
    #[error(
        "neno cannot install neno-server into {root}: {at} is on a read-only file system. \
         Set XDG_DATA_HOME to a writable directory in a file your shell reads for SSH commands \
         (such as ~/.bashrc), or ask the Host's administrator for a writable home directory"
    )]
    ReadOnly {
        /// The install directory.
        root: String,
        /// The part of its path that exists.
        at: String,
    },
    /// No room for the Release (a full disk or a used-up quota).
    #[error(
        "there is not enough space to install neno-server into {root}: it needs {} MiB, \
         and {} on that file system. Free some space (or raise your disk quota) and connect again",
        mib(*needed),
        match available_kib { Some(kib) => format!("{} MiB are free", kib / 1024), None => "it is full".to_owned() }
    )]
    DiskFull {
        /// The install directory.
        root: String,
        /// The KiB available, as `df` reports them.
        available_kib: Option<u64>,
        /// The bytes needed.
        needed: u64,
    },
    /// A directory on the way is not writable by the user.
    #[error(
        "neno cannot create {path}: {at} is not writable by you ({owner}). Make it yours \
         (`chown`) or writable, or set XDG_DATA_HOME to a directory you own"
    )]
    PermissionDenied {
        /// What neno tried to create.
        path: String,
        /// The directory that refused it.
        at: String,
        /// Its mode, owner and group, as `ls -ld` shows them.
        owner: String,
    },
    /// Writing failed for another reason.
    #[error("neno cannot write {path} on this Host: {detail}")]
    WriteFailed {
        /// What neno tried to write.
        path: String,
        /// The error the Host reported.
        detail: String,
    },
    /// The install directory's file system is mounted `noexec`.
    #[error(
        "neno-server cannot run from {root}, because {mount_point} is mounted noexec. \
         Set XDG_DATA_HOME to a directory on a file system that allows running programs, \
         in a file your shell reads for SSH commands (such as ~/.bashrc)"
    )]
    NoExec {
        /// The install directory.
        root: String,
        /// The mount point of its file system.
        mount_point: String,
    },
    /// The Host refuses to run programs from the install directory for
    /// another reason, such as an SELinux or fapolicyd policy.
    #[error(
        "this Host refuses to run programs from {root} (on {mount_point}). A security policy \
         such as SELinux or fapolicyd may forbid running programs from your home directory; \
         ask the Host's administrator"
    )]
    ExecRefused {
        /// The install directory.
        root: String,
        /// The mount point of its file system.
        mount_point: String,
    },
    /// Another neno on the same machine is installing and didn't finish
    /// in time.
    #[error(
        "another neno is installing neno-server on this Host ({owner}) and did not finish \
         within {} s. If it is stuck, end it with `kill {}` and connect again",
        waited.as_secs(),
        owner.pid.map_or_else(|| "<pid>".to_owned(), |pid| pid.to_string())
    )]
    InstallBusy {
        /// The lock.
        lock: String,
        /// Who holds it.
        owner: LockOwner,
        /// How long neno waited.
        waited: Duration,
    },
    /// The install lock was taken on another machine that shares this
    /// home directory, so neno can't tell whether it is stale.
    #[error(
        "an install lock from another machine is in the way: {lock} was taken by {owner}, \
         which shares this home directory, so neno cannot tell whether that install is still \
         running. If no neno is installing there, delete {lock} and connect again"
    )]
    StaleLock {
        /// The lock.
        lock: String,
        /// Who took it.
        owner: LockOwner,
    },
    /// The upload ended early; nothing was installed.
    #[error(
        "the upload of neno-server stopped after {received} of {expected} bytes; nothing was installed"
    )]
    UploadIncomplete {
        /// The binary's size.
        expected: u64,
        /// What arrived.
        received: u64,
    },
    /// The uploaded binary is not the one sent; nothing was installed.
    #[error(
        "the uploaded neno-server is corrupt: it reports SHA-256 {reported}, but {expected} \
         was sent. Nothing was installed"
    )]
    DigestMismatch {
        /// The digest of the binary that was sent.
        expected: String,
        /// The digest the uploaded binary reported (empty if none).
        reported: String,
    },
    /// Another Client installed its own build of this Release ID, which
    /// differs from this Client's: both Clients carry the same Release ID
    /// but not the same binary (one of them is a rebuild).
    #[error(
        "the Host has another build of neno-server {release_id} installed by another neno \
         (SHA-256 {reported}, while this neno's is {expected}): two different neno builds \
         with the same Release ID keep replacing each other's server. Use the same neno build \
         on every computer that connects to this Host"
    )]
    OtherBuild {
        /// The Release ID both builds carry.
        release_id: String,
        /// This Client's digest.
        expected: String,
        /// The digest of the installed copy.
        reported: String,
    },
    /// The uploaded binary is another Release than the one asked for.
    #[error(
        "the uploaded neno-server is Release {reported:?}, not {expected:?}; nothing was installed"
    )]
    WrongRelease {
        /// The Release ID asked for.
        expected: String,
        /// The Release ID the binary reported.
        reported: String,
    },
    /// The uploaded binary didn't run on the Host; nothing was installed.
    #[error("the uploaded neno-server did not run on this Host (exit status {status}): {output}")]
    ServerFailed {
        /// Its exit status.
        status: String,
        /// What it printed.
        output: String,
    },
    /// A script ended without saying why.
    #[error(
        "the installer's {step} step failed on this Host (exit status {}): {output}",
        exit_status.map_or_else(|| "none".to_owned(), |s| s.to_string())
    )]
    ScriptFailed {
        /// The step.
        step: Step,
        /// Its exit status.
        exit_status: Option<u32>,
        /// What it printed.
        output: String,
    },
    /// The Host's answer made no sense.
    #[error("the installer's {step} step got an answer it does not understand: {detail}")]
    Protocol {
        /// The step.
        step: Step,
        /// What was wrong.
        detail: String,
    },
    /// The Host stopped answering.
    #[error("the installer's {step} step got no answer from the Host for {} s", after.as_secs())]
    TimedOut {
        /// The step.
        step: Step,
        /// How long neno waited.
        after: Duration,
    },
    /// The link to the Host failed: a channel couldn't be opened or
    /// written to.
    #[error(transparent)]
    Channel(#[from] ChannelError),
}

fn mib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}
