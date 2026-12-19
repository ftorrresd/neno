//! neno's built-in SSH client.
//!
//! [`connect`] opens an authenticated [`SshConnection`] to a Host described
//! by an [`SshTarget`]. It tries the target's [`AuthMethod`]s in order:
//! private key files (OpenSSH, PKCS#8, PEM and PuTTY formats, encrypted or
//! not), OpenSSH user certificates (from files or the agent), ssh-agents
//! (never forwarded), passwords and keyboard-interactive prompts. Kerberos
//! (GSSAPI) and security keys without an agent fail with a clear error.
//! Passwords that log in are kept in memory only ([`Passwords`]). Host keys
//! are checked by neno itself ([`KnownHosts`], ADR 0008). Questions for the
//! user (trusting a new host key, passphrases, passwords, prompts) go to a
//! [`Prompter`].
//!
//! [`SshConfig::resolve`] turns a Host's address, which may be any alias
//! from the user's `~/.ssh/config`, into the [`SshTarget`] that `ssh` would
//! use, with a [`ConfigWarning`] for each directive that changes the
//! connection but that neno doesn't honour. Resolve before every connect:
//! the file is read afresh each time.
//!
//! An [`SshConnection`] is the Host's [`crate::channel::HostChannels`]: each
//! command runs on an exec channel of its own.
//!
//! russh does the protocol, with the statically linked aws-lc-rs crypto
//! backend; no OpenSSL is involved.

mod auth;
mod channels;
mod client;
mod config;
mod key_file;
mod known_hosts;
mod passwords;
mod prompter;

pub use auth::{AgentSocket, AuthAttempt, AuthMethod, AuthOutcome, PASSWORD_ATTEMPTS};
pub(crate) use client::connect_reporting;
pub use client::{ExecOutput, SshConnection, SshError, SshTarget, connect};
pub use config::{
    ConfigWarning, Destination, LocalAccount, ResolvedHost, SshConfig, SshConfigError,
};
pub use key_file::{CertificateError, KeyFileError, PASSPHRASE_ATTEMPTS, load_private_key};
pub use known_hosts::{
    ChangedHostKey, HostKeyCheck, KnownHostLine, KnownHosts, KnownHostsFiles, NewHostKey,
    RevokedHostKey, known_hosts_name,
};
pub use passwords::Passwords;
pub use prompter::{
    BoxFuture, HostKeyDecision, KeyboardInteractivePrompt, KeyboardInteractiveRequest,
    PassphraseRequest, PasswordRequest, Prompter,
};
pub use russh::keys::{PrivateKey, PublicKey};
