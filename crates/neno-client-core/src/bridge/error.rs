//! What can go wrong talking to a bridge.

use std::time::Duration;

use neno_proto::ErrorCode;

use crate::install::InstallError;
use crate::replica::ReplicaError;
use crate::ssh::{SshConfigError, SshError};

/// Why a bridge request, or an attach, failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BridgeError {
    /// The bridge couldn't be started on the Host.
    #[error("cannot start neno-server's bridge: {0}")]
    Launch(String),
    /// Text came from the Host where the bridge's first message should
    /// be: the account's login scripts print something even when no
    /// terminal is attached.
    #[error(
        "the Host's login scripts printed text before neno-server's bridge could start, which \
         breaks neno's connection; make them print only for interactive shells. They printed: \
         {output:?}"
    )]
    Noise {
        /// What arrived (up to 4 KiB).
        output: String,
    },
    /// The bridge's channel closed (the link dropped, the bridge failed,
    /// or the Client fell behind).
    #[error("the connection to neno-server closed: {reason}")]
    Closed {
        /// What is known about why.
        reason: String,
    },
    /// The Host's `neno-server` doesn't offer what this Client needs.
    #[error(
        "neno-server {release_id} on the Host lacks what this neno needs ({}); Update it",
        missing.join(", ")
    )]
    Unsupported {
        /// The Release that answered.
        release_id: String,
        /// The capabilities it lacks.
        missing: Vec<String>,
    },
    /// The bridge or the Session's worker refused the request.
    #[error("{}", .0.message)]
    Refused(neno_proto::Error),
    /// No answer came in time.
    #[error("neno-server did not answer {what} within {} s", after.as_secs())]
    Timeout {
        /// The request.
        what: &'static str,
        /// The limit.
        after: Duration,
    },
    /// The other side broke the protocol.
    #[error("neno-server broke the protocol: {0}")]
    Protocol(String),
    /// The replica couldn't load the Session's screen.
    #[error("cannot show the Session: {0}")]
    Replica(#[from] ReplicaError),
    /// The Connection to the Host isn't up now.
    #[error("not connected to the Host: {state}")]
    NotConnected {
        /// The Connection's state, as text.
        state: String,
    },
}

impl BridgeError {
    /// The error code, when the bridge or the worker refused.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            BridgeError::Refused(error) => Some(error.code()),
            _ => None,
        }
    }
}

/// Why connecting to a Host failed, step by step.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConnectError {
    /// The Host's ssh_config settings can't be used.
    #[error(transparent)]
    Config(#[from] SshConfigError),
    /// The SSH connection or login failed.
    #[error(transparent)]
    Ssh(#[from] SshError),
    /// The user's own `ssh` failed, or ended before neno-server's mux
    /// started ([`crate::system_ssh`]).
    #[error(transparent)]
    SystemSsh(#[from] crate::system_ssh::SystemSshError),
    /// `neno-server` couldn't be installed.
    #[error(transparent)]
    Install(#[from] InstallError),
    /// The bridge couldn't be started.
    #[error(transparent)]
    Bridge(#[from] BridgeError),
    /// The Host's Releases couldn't be set up
    /// ([`crate::releases::HostSessions::open`]).
    #[error(transparent)]
    Release(#[from] crate::releases::ReleaseError),
}
