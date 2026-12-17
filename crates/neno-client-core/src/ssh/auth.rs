//! Authentication: the methods an [`SshTarget`] lists, tried in order
//! among those the Host accepts, including logins that need several
//! methods (`AuthenticationMethods publickey,keyboard-interactive`).

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use russh::client::{AuthResult, Handle};
use russh::keys::PrivateKeyWithHashAlg;
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::{MethodKind, MethodSet};

use super::client::{ClientHandler, SshError, SshTarget};
use super::key_file::{KeyFileError, load_private_key};
use super::prompter::{PasswordRequest, Prompter};

/// How many passwords are tried in one login before giving up, as with
/// OpenSSH's `NumberOfPasswordPrompts`.
pub const PASSWORD_ATTEMPTS: u32 = 3;

/// One way to authenticate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthMethod {
    /// Every key an ssh-agent holds. The agent is never forwarded.
    Agent(AgentSocket),
    /// A private key file. Its passphrase, if any, comes from the
    /// [`Prompter`].
    KeyFile(PathBuf),
    /// The account's password: the one [`SshTarget::passwords`] remembers,
    /// or else one from [`Prompter::password`].
    Password,
}

/// Where the ssh-agent listens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentSocket {
    /// The socket named by `SSH_AUTH_SOCK`, read when connecting.
    Env,
    /// This socket (`IdentityAgent`).
    Path(PathBuf),
}

impl AuthMethod {
    /// The SSH method it uses.
    fn kind(&self) -> MethodKind {
        match self {
            AuthMethod::Agent(_) | AuthMethod::KeyFile(_) => MethodKind::PublicKey,
            AuthMethod::Password => MethodKind::Password,
        }
    }
}

impl fmt::Display for AuthMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthMethod::Agent(AgentSocket::Env) => f.write_str("ssh-agent (SSH_AUTH_SOCK)"),
            AuthMethod::Agent(AgentSocket::Path(path)) => {
                write!(f, "ssh-agent at {}", path.display())
            }
            AuthMethod::KeyFile(path) => write!(f, "key {}", path.display()),
            AuthMethod::Password => f.write_str("password"),
        }
    }
}

/// What happened to one authentication method.
#[derive(Debug)]
pub struct AuthAttempt {
    /// The method.
    pub method: AuthMethod,
    /// Why it didn't log in.
    pub outcome: AuthOutcome,
}

/// Why an authentication method didn't log in.
#[derive(Debug)]
#[non_exhaustive]
pub enum AuthOutcome {
    /// The Host refused it (for the agent: every key it holds).
    Refused,
    /// The Host accepted it but wants another method as well, and none
    /// of the remaining ones logged in.
    PartialSuccess,
    /// The Host doesn't accept this method (it accepts the ones listed).
    NotOffered(Vec<String>),
    /// The user gave no answer.
    Cancelled,
    /// The key file couldn't be used.
    KeyFile(KeyFileError),
    /// No ssh-agent could be reached.
    AgentUnavailable(String),
    /// The ssh-agent holds no keys.
    AgentEmpty,
}

impl fmt::Display for AuthAttempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let method = &self.method;
        match &self.outcome {
            AuthOutcome::Refused => write!(f, "{method}: refused by the Host"),
            AuthOutcome::PartialSuccess => write!(
                f,
                "{method}: accepted, but the Host also wants another method"
            ),
            AuthOutcome::NotOffered(accepted) => write!(
                f,
                "{method}: not accepted by the Host (it accepts {})",
                method_list(accepted)
            ),
            AuthOutcome::Cancelled => write!(f, "{method}: no answer was given"),
            AuthOutcome::KeyFile(error) => write!(f, "{method}: {error}"),
            AuthOutcome::AgentUnavailable(why) => write!(f, "{method}: {why}"),
            AuthOutcome::AgentEmpty => write!(f, "{method}: holds no keys"),
        }
    }
}

/// `a, b` or `nothing`.
pub(super) fn method_list(methods: &[String]) -> String {
    if methods.is_empty() {
        "nothing neno knows".to_owned()
    } else {
        methods.join(", ")
    }
}

fn names(methods: &MethodSet) -> Vec<String> {
    methods
        .iter()
        .filter(|kind| **kind != MethodKind::None)
        .map(String::from)
        .collect()
}

/// The methods neno can use.
fn supported(kind: MethodKind) -> bool {
    matches!(
        kind,
        MethodKind::PublicKey | MethodKind::Password | MethodKind::KeyboardInteractive
    )
}

/// What one method achieved.
enum Step {
    /// Logged in.
    Success,
    /// Accepted, but the Host wants more; these methods may follow.
    Partial(MethodSet),
    /// Didn't log in. The Host's latest list of methods, if it sent one.
    Failed(AuthOutcome, Option<MethodSet>),
}

impl Step {
    fn from_result(result: AuthResult) -> Step {
        match result {
            AuthResult::Success => Step::Success,
            AuthResult::Failure {
                remaining_methods,
                partial_success: true,
            } => Step::Partial(remaining_methods),
            AuthResult::Failure {
                remaining_methods, ..
            } => Step::Failed(AuthOutcome::Refused, Some(remaining_methods)),
        }
    }
}

/// One login: the connection being authenticated and what it needs.
pub(super) struct Login<'a> {
    pub(super) handle: &'a mut Handle<ClientHandler>,
    pub(super) target: &'a SshTarget,
    pub(super) prompter: &'a dyn Prompter,
    pub(super) timed_out: &'a dyn Fn() -> SshError,
}

impl Login<'_> {
    /// Tries the target's methods in order, skipping those the Host
    /// doesn't accept. After a partial success the Host's list changes, so
    /// the methods not tried yet are considered again from the start, as
    /// OpenSSH does.
    pub(super) async fn authenticate(mut self) -> Result<(), SshError> {
        let target = self.target;
        let mut accepted = match within(
            target,
            self.timed_out,
            self.handle.authenticate_none(&target.user),
        )
        .await??
        {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure {
                remaining_methods, ..
            } => remaining_methods,
        };
        let mut tried = vec![false; target.auth.len()];
        let mut attempts = Vec::new();
        'methods: loop {
            for (index, method) in target.auth.iter().enumerate() {
                if tried[index] || !accepted.contains(&method.kind()) {
                    continue;
                }
                tried[index] = true;
                match self.try_method(method).await? {
                    Step::Success => return Ok(()),
                    Step::Partial(remaining) => {
                        attempts.push(AuthAttempt {
                            method: method.clone(),
                            outcome: AuthOutcome::PartialSuccess,
                        });
                        accepted = remaining;
                        continue 'methods;
                    }
                    Step::Failed(outcome, remaining) => {
                        attempts.push(AuthAttempt {
                            method: method.clone(),
                            outcome,
                        });
                        if let Some(remaining) = remaining {
                            accepted = remaining;
                        }
                        if self.handle.is_closed() {
                            return Err(russh::Error::Disconnect.into());
                        }
                    }
                }
            }
            break;
        }
        let accepted_names = names(&accepted);
        for (index, method) in target.auth.iter().enumerate() {
            if !tried[index] {
                attempts.push(AuthAttempt {
                    method: method.clone(),
                    outcome: AuthOutcome::NotOffered(accepted_names.clone()),
                });
            }
        }
        if !accepted.iter().any(|kind| supported(*kind)) {
            return Err(SshError::AuthenticationNotSupported {
                user: target.user.clone(),
                host: target.address(),
                methods: accepted_names,
                attempts,
            });
        }
        Err(SshError::AuthenticationFailed {
            user: target.user.clone(),
            host: target.address(),
            attempts,
        })
    }

    async fn try_method(&mut self, method: &AuthMethod) -> Result<Step, SshError> {
        match method {
            AuthMethod::Agent(socket) => self.agent(socket).await,
            AuthMethod::KeyFile(path) => match load_private_key(path, self.prompter).await {
                Err(error) => Ok(Step::Failed(AuthOutcome::KeyFile(error), None)),
                Ok(key) => {
                    let hash = self.rsa_hash().await?;
                    let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                    let user = &self.target.user;
                    let result = within(
                        self.target,
                        self.timed_out,
                        self.handle.authenticate_publickey(user, key),
                    )
                    .await??;
                    Ok(Step::from_result(result))
                }
            },
            AuthMethod::Password => self.password().await,
        }
    }

    /// Tries the remembered password, then asks the user, up to
    /// [`PASSWORD_ATTEMPTS`] passwords in all.
    async fn password(&mut self) -> Result<Step, SshError> {
        let target = self.target;
        let (user, host, port) = (&target.user, &target.host, target.port);
        let mut remembered = target.passwords.get(user, host, port);
        let mut last = None;
        for attempt in 1..=PASSWORD_ATTEMPTS {
            let (password, typed) = match remembered.take() {
                Some(password) => (password, false),
                None => {
                    let request = PasswordRequest {
                        user: user.clone(),
                        host: host.clone(),
                        port,
                        attempt,
                    };
                    match self.prompter.password(&request).await {
                        Some(password) => (password, true),
                        None => return Ok(Step::Failed(AuthOutcome::Cancelled, last)),
                    }
                }
            };
            let result = within(
                target,
                self.timed_out,
                self.handle.authenticate_password(user, password.expose()),
            )
            .await??;
            match Step::from_result(result) {
                Step::Failed(_, remaining) => {
                    if !typed {
                        target.passwords.forget(user, host, port);
                    }
                    let still_accepted = remaining
                        .as_ref()
                        .is_none_or(|methods| methods.contains(&MethodKind::Password));
                    last = remaining;
                    if !still_accepted || self.handle.is_closed() {
                        break;
                    }
                }
                step => {
                    target.passwords.remember(user, host, port, password);
                    return Ok(step);
                }
            }
        }
        Ok(Step::Failed(AuthOutcome::Refused, last))
    }

    /// Tries every key the agent holds.
    async fn agent(&mut self, socket: &AgentSocket) -> Result<Step, SshError> {
        let path = match socket {
            AgentSocket::Path(path) => path.clone(),
            AgentSocket::Env => match std::env::var_os("SSH_AUTH_SOCK") {
                Some(path) if !path.is_empty() => PathBuf::from(path),
                _ => {
                    return Ok(unavailable("SSH_AUTH_SOCK is not set".to_owned()));
                }
            },
        };
        let mut agent = match AgentClient::connect_uds(&path).await {
            Ok(agent) => agent,
            Err(error) => {
                return Ok(unavailable(format!(
                    "cannot connect to {}: {error}",
                    path.display()
                )));
            }
        };
        if let Some(binding) = self.handle.agent_session_binding() {
            // Lets the agent use destination-constrained keys. Older agents
            // don't know the extension; that's fine.
            let _ = agent.bind_session(binding, false).await;
        }
        let identities = match agent.request_identities().await {
            Ok(identities) => identities,
            Err(error) => return Ok(unavailable(format!("cannot list its keys: {error}"))),
        };
        let keys: Vec<_> = identities
            .into_iter()
            .filter_map(|identity| match identity {
                AgentIdentity::PublicKey { key, .. } => Some(key),
                AgentIdentity::Certificate { .. } => None,
            })
            .collect();
        if keys.is_empty() {
            return Ok(Step::Failed(AuthOutcome::AgentEmpty, None));
        }
        let user = &self.target.user;
        let mut last = None;
        for key in keys {
            let hash = self.rsa_hash().await?;
            let result = within(
                self.target,
                self.timed_out,
                self.handle
                    .authenticate_publickey_with(user, key, hash, &mut agent),
            )
            .await?;
            // An agent that won't sign with one key (a confirmation declined,
            // say) doesn't stop the others from being tried.
            match result.map(Step::from_result) {
                Ok(Step::Failed(_, remaining)) => last = remaining,
                Ok(step) => return Ok(step),
                Err(_) => {}
            }
            if self.handle.is_closed() {
                return Err(russh::Error::Disconnect.into());
            }
        }
        Ok(Step::Failed(AuthOutcome::Refused, last))
    }

    /// The hash for RSA signatures: rsa-sha2-512 or -256, or SHA-1
    /// (`ssh-rsa`) for Hosts that announce neither.
    async fn rsa_hash(&self) -> Result<Option<russh::keys::HashAlg>, SshError> {
        Ok(within(
            self.target,
            self.timed_out,
            self.handle.best_supported_rsa_hash(),
        )
        .await??
        .flatten())
    }
}

/// Runs one network step within the target's connect timeout.
async fn within<T>(
    target: &SshTarget,
    timed_out: &dyn Fn() -> SshError,
    step: impl Future<Output = T>,
) -> Result<T, SshError> {
    tokio::time::timeout(target.connect_timeout, step)
        .await
        .map_err(|_| timed_out())
}

fn unavailable(why: String) -> Step {
    Step::Failed(AuthOutcome::AgentUnavailable(why), None)
}
