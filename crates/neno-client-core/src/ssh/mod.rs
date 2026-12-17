//! neno's built-in SSH client.
//!
//! [`connect`] opens an authenticated [`SshConnection`] to a Host described
//! by an [`SshTarget`]. It authenticates with private key files (OpenSSH,
//! PKCS#8, PEM and PuTTY formats, encrypted or not) and ssh-agents, and it
//! never forwards the agent. Host keys are checked by neno itself
//! ([`KnownHosts`], ADR 0008). Questions for the user (trusting a new host
//! key, key passphrases) go to a [`Prompter`].
//!
//! russh does the protocol, with the statically linked aws-lc-rs crypto
//! backend; no OpenSSL is involved.

mod auth;
mod client;
mod key_file;
mod known_hosts;
mod passwords;
mod prompter;

pub use auth::{AgentSocket, AuthAttempt, AuthMethod, AuthOutcome, PASSWORD_ATTEMPTS};
pub use client::{ExecOutput, SshConnection, SshError, SshTarget, connect};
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
