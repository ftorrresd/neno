//! Questions the SSH layer asks the user, answered by the caller (the GUI,
//! or a test).

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use super::known_hosts::NewHostKey;
use crate::Secret;

/// A boxed future, so that [`Prompter`] can be used as `dyn Prompter`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Answers the SSH layer's questions. Every method has a default that
/// declines, so an implementation overrides only what it can answer.
///
/// The answers may take as long as the user needs: the connection timeout
/// doesn't run while a question is open (the Host's own `LoginGraceTime`,
/// usually 120 s, still does).
pub trait Prompter: Send + Sync {
    /// A Host presented a host key that no known_hosts file lists. Show its
    /// fingerprint and ask whether to trust it. [`HostKeyDecision::Trust`]
    /// records it in neno's own known_hosts file and continues; anything
    /// else refuses the connection.
    fn confirm_new_host_key<'a>(&'a self, key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        let _ = key;
        Box::pin(async { HostKeyDecision::Refuse })
    }

    /// A private key file is encrypted. Return its passphrase, or `None` to
    /// skip the key. A wrong passphrase is asked again, up to
    /// [`PASSPHRASE_ATTEMPTS`](super::PASSPHRASE_ATTEMPTS) times.
    fn key_passphrase<'a>(
        &'a self,
        request: &'a PassphraseRequest,
    ) -> BoxFuture<'a, Option<Secret>> {
        let _ = request;
        Box::pin(async { None })
    }
}

/// The answer to [`Prompter::confirm_new_host_key`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyDecision {
    /// Trust the key: record it in neno's own known_hosts file.
    Trust,
    /// Refuse the connection.
    Refuse,
}

/// A request for a private key's passphrase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassphraseRequest {
    /// The key file.
    pub path: PathBuf,
    /// 1 for the first request; more means the previous passphrase was wrong.
    pub attempt: u32,
}
