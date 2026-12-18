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

    /// The Host wants the account's password and the Client doesn't
    /// remember a working one. Return it, or `None` to skip password
    /// logins. A refused password is asked again, up to
    /// [`SshTarget::password_attempts`](super::SshTarget::password_attempts)
    /// times. A password
    /// that logs in is remembered in [`SshTarget::passwords`](super::SshTarget::passwords).
    fn password<'a>(&'a self, request: &'a PasswordRequest) -> BoxFuture<'a, Option<Secret>> {
        let _ = request;
        Box::pin(async { None })
    }

    /// One round of a keyboard-interactive login: show the Host's text and
    /// prompts, and return one answer per prompt, in order. `None` (or a
    /// different number of answers) abandons the login. A Host may ask
    /// several rounds; each comes as its own request.
    fn keyboard_interactive<'a>(
        &'a self,
        request: &'a KeyboardInteractiveRequest,
    ) -> BoxFuture<'a, Option<Vec<Secret>>> {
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

/// A request for the account's password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordRequest {
    /// The remote account.
    pub user: String,
    /// The Host's address (`HostName`).
    pub host: String,
    /// The SSH port.
    pub port: u16,
    /// 1 for the first password tried in this login; more means the
    /// previous one (typed or remembered) was refused.
    pub attempt: u32,
}

/// One round of keyboard-interactive prompts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyboardInteractiveRequest {
    /// The remote account.
    pub user: String,
    /// The Host's address (`HostName`).
    pub host: String,
    /// The SSH port.
    pub port: u16,
    /// A title the Host gives this round; often empty.
    pub name: String,
    /// Text to show above the prompts; often empty.
    pub instructions: String,
    /// The questions, at least one.
    pub prompts: Vec<KeyboardInteractivePrompt>,
    /// 1 for the first round of this exchange, 2 for the next, and so on.
    pub round: u32,
    /// 1 for the first exchange in this login; more means the previous
    /// one failed and the Host starts over.
    pub attempt: u32,
}

/// One keyboard-interactive question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyboardInteractivePrompt {
    /// The question, such as `Password: ` or `Verification code: `.
    pub text: String,
    /// Whether the answer may be shown as it is typed. When false, hide it
    /// (a password or one-time code).
    pub echo: bool,
}
