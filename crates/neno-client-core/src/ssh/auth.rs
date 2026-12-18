//! Authentication: the methods an [`SshTarget`] lists, tried in order
//! among those the Host accepts, including logins that need several
//! methods (`AuthenticationMethods publickey,keyboard-interactive`).

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse, Prompt};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::keys::{Certificate, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use russh::{MethodKind, MethodSet};

use super::client::{ClientHandler, SshError, SshTarget};
use super::key_file::{
    CertificateError, KeyFileError, certificate_next_to, load_certificate, load_private_key,
    public_key_of,
};
use super::prompter::{
    KeyboardInteractivePrompt, KeyboardInteractiveRequest, PasswordRequest, Prompter,
};

/// How many passwords are tried in one login before giving up, unless
/// [`SshTarget::password_attempts`] says otherwise: OpenSSH's default
/// `NumberOfPasswordPrompts`.
pub const PASSWORD_ATTEMPTS: u32 = 3;

/// The most rounds of prompts one keyboard-interactive exchange may take,
/// so that a misbehaving Host can't keep the Client answering forever.
const MAX_ROUNDS: usize = 64;

/// One way to authenticate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthMethod {
    /// Every key and certificate an ssh-agent holds, in the agent's order,
    /// except those an earlier method offered already. The agent is never
    /// forwarded.
    Agent(AgentSocket),
    /// The keys an ssh-agent holds for these key files, matched by public
    /// key: from the file itself if it is a public key, `<file>.pub`, or
    /// the private key file. This is how `IdentityFile` uses the agent: no
    /// passphrase is asked, and only the public key needs to be on disk.
    AgentKeys {
        /// The agent.
        socket: AgentSocket,
        /// The key files whose keys to use.
        key_files: Vec<PathBuf>,
    },
    /// A private key file. Its passphrase, if any, comes from the
    /// [`Prompter`]. If `<file>-cert.pub` holds an OpenSSH certificate for
    /// the key, the certificate is offered first, as `ssh` does. Skipped,
    /// without asking for the passphrase, when an earlier method offered
    /// the same key (and certificate) already.
    KeyFile(PathBuf),
    /// An OpenSSH user certificate and the private key file it certifies
    /// (`CertificateFile` with an `IdentityFile`).
    Certificate {
        /// The certificate (`…-cert.pub`).
        certificate: PathBuf,
        /// The private key file. Its passphrase, if any, comes from the
        /// [`Prompter`].
        key: PathBuf,
    },
    /// The account's password: the one [`SshTarget::passwords`] remembers,
    /// or else one from [`Prompter::password`].
    Password,
    /// Keyboard-interactive: the Host's questions (a password, one-time
    /// codes, challenge questions), in as many rounds as it asks, each
    /// answered through [`Prompter::keyboard_interactive`]. A round that
    /// asks only for the account's password (`Password: `) is answered
    /// with the password [`SshTarget::passwords`] remembers, if any; every
    /// other question is asked each time.
    KeyboardInteractive,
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
            AuthMethod::Agent(_)
            | AuthMethod::AgentKeys { .. }
            | AuthMethod::KeyFile(_)
            | AuthMethod::Certificate { .. } => MethodKind::PublicKey,
            AuthMethod::Password => MethodKind::Password,
            AuthMethod::KeyboardInteractive => MethodKind::KeyboardInteractive,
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
            AuthMethod::AgentKeys { socket, key_files } => {
                let files: Vec<String> = key_files
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect();
                write!(
                    f,
                    "{} for {}",
                    AuthMethod::Agent(socket.clone()),
                    files.join(", ")
                )
            }
            AuthMethod::KeyFile(path) => write!(f, "key {}", path.display()),
            AuthMethod::Certificate { certificate, key } => write!(
                f,
                "certificate {} with key {}",
                certificate.display(),
                key.display()
            ),
            AuthMethod::Password => f.write_str("password"),
            AuthMethod::KeyboardInteractive => f.write_str("keyboard-interactive"),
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
    /// The certificate file couldn't be used.
    Certificate(CertificateError),
    /// No ssh-agent could be reached.
    AgentUnavailable(String),
    /// The ssh-agent holds no keys (for [`AuthMethod::AgentKeys`]: none of
    /// those key files' keys).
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
            AuthOutcome::Certificate(error) => write!(f, "{method}: {error}"),
            AuthOutcome::AgentUnavailable(why) => write!(f, "{method}: {why}"),
            AuthOutcome::AgentEmpty => match method {
                AuthMethod::AgentKeys { .. } => write!(f, "{method}: holds none of their keys"),
                _ => write!(f, "{method}: holds no keys"),
            },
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
    /// Offered nothing new: an earlier method offered the same keys.
    Skipped,
    /// Didn't log in, and left the connection unfit for another method:
    /// the user gave no answer, and the Host's refusal never came.
    Ended(AuthOutcome),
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
    pub(super) timed_out: &'a (dyn Fn() -> SshError + Sync),
    /// The Host's identification string, for working around old servers.
    pub(super) server_id: &'a str,
    /// What has been offered so far: like `ssh`, neno never offers a key
    /// or certificate twice.
    pub(super) offered: Offered,
}

/// The keys and certificates offered so far in one login, and the private
/// keys loaded, so that no passphrase is asked twice.
#[derive(Default)]
pub(super) struct Offered {
    keys: Vec<PublicKey>,
    certificates: Vec<Certificate>,
    loaded: Vec<(PathBuf, Arc<PrivateKey>)>,
}

impl Offered {
    fn has_key(&self, key: &PublicKey) -> bool {
        holds(&self.keys, key)
    }

    fn has_certificate(&self, certificate: &Certificate) -> bool {
        self.certificates.contains(certificate)
    }

    /// Records `key`; false if it was offered before.
    fn key(&mut self, key: &PublicKey) -> bool {
        let new = !self.has_key(key);
        if new {
            self.keys.push(key.clone());
        }
        new
    }

    /// Records `certificate`; false if it was offered before.
    fn certificate(&mut self, certificate: &Certificate) -> bool {
        let new = !self.has_certificate(certificate);
        if new {
            self.certificates.push(certificate.clone());
        }
        new
    }
}

/// Whether `keys` holds `key`.
fn holds(keys: &[PublicKey], key: &PublicKey) -> bool {
    keys.iter().any(|held| held.key_data() == key.key_data())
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
                    Step::Skipped => {}
                    Step::Ended(outcome) => {
                        attempts.push(AuthAttempt {
                            method: method.clone(),
                            outcome,
                        });
                        return Err(SshError::AuthenticationFailed {
                            user: target.user.clone(),
                            host: target.address(),
                            attempts,
                        });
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
            AuthMethod::Agent(socket) => self.agent(socket, None).await,
            AuthMethod::AgentKeys { socket, key_files } => {
                let wanted: Vec<PublicKey> = key_files
                    .iter()
                    .filter_map(|path| public_key_of(path))
                    .collect();
                self.agent(socket, Some(&wanted)).await
            }
            AuthMethod::KeyFile(path) => self.key_file(path).await,
            AuthMethod::Certificate {
                certificate: certificate_path,
                key: key_path,
            } => {
                let certificate = match load_certificate(certificate_path) {
                    Ok(certificate) => certificate,
                    Err(error) => return Ok(Step::Failed(AuthOutcome::Certificate(error), None)),
                };
                let key = match self.load(key_path).await {
                    Ok(key) => key,
                    Err(error) => return Ok(Step::Failed(AuthOutcome::KeyFile(error), None)),
                };
                if !certifies(&certificate, &key) {
                    let error = CertificateError::OtherKey {
                        path: certificate_path.clone(),
                        key: key_path.clone(),
                    };
                    return Ok(Step::Failed(AuthOutcome::Certificate(error), None));
                }
                if !self.offered.certificate(&certificate) {
                    return Ok(Step::Skipped);
                }
                self.certificate(key, certificate).await
            }
            AuthMethod::Password => self.password().await,
            AuthMethod::KeyboardInteractive => self.keyboard_interactive().await,
        }
    }

    /// The private key in `path`, asking for its passphrase only the first
    /// time in this login.
    async fn load(&mut self, path: &Path) -> Result<Arc<PrivateKey>, KeyFileError> {
        if let Some((_, key)) = self.offered.loaded.iter().find(|(p, _)| p == path) {
            return Ok(key.clone());
        }
        let key = Arc::new(load_private_key(path, self.prompter).await?);
        self.offered.loaded.push((path.to_owned(), key.clone()));
        Ok(key)
    }

    /// Offers a key file's certificate (`<file>-cert.pub`), if any, then
    /// the key itself, leaving out what was offered before.
    async fn key_file(&mut self, path: &Path) -> Result<Step, SshError> {
        // Like `ssh`, ignore a certificate next to the key that can't be
        // read or is for another key.
        let certificate = load_certificate(&certificate_next_to(path)).ok();
        let key_offered = public_key_of(path).is_some_and(|key| self.offered.has_key(&key));
        let certificate_offered = certificate
            .as_ref()
            .is_none_or(|certificate| self.offered.has_certificate(certificate));
        if key_offered && certificate_offered {
            // Not even the passphrase is asked.
            return Ok(Step::Skipped);
        }
        let key = match self.load(path).await {
            Ok(key) => key,
            Err(error) => return Ok(Step::Failed(AuthOutcome::KeyFile(error), None)),
        };
        let certificate = certificate.filter(|certificate| certifies(certificate, &key));
        let mut step = Step::Skipped;
        if let Some(certificate) = certificate
            && self.offered.certificate(&certificate)
        {
            step = self.certificate(key.clone(), certificate).await?;
            if !matches!(step, Step::Failed(..)) {
                return Ok(step);
            }
        }
        if !self.offered.key(key.public_key()) {
            return Ok(step);
        }
        let hash = self.rsa_hash().await?;
        let key = PrivateKeyWithHashAlg::new(key, hash);
        let user = &self.target.user;
        let result = within(
            self.target,
            self.timed_out,
            self.handle.authenticate_publickey(user, key),
        )
        .await??;
        Ok(Step::from_result(result))
    }

    /// Offers an OpenSSH certificate, signing with its private key.
    async fn certificate(
        &mut self,
        key: Arc<PrivateKey>,
        certificate: Certificate,
    ) -> Result<Step, SshError> {
        let hash = self.certificate_rsa_hash().await?;
        let key = PrivateKeyWithHashAlg::new(key, hash);
        let user = &self.target.user;
        let result = within(
            self.target,
            self.timed_out,
            self.handle
                .authenticate_openssh_cert(user, key, certificate),
        )
        .await??;
        Ok(Step::from_result(result))
    }

    /// Tries the remembered password, then asks the user, up to
    /// [`SshTarget::password_attempts`] passwords in all.
    async fn password(&mut self) -> Result<Step, SshError> {
        let target = self.target;
        let (user, host, port) = (&target.user, &target.host, target.port);
        let mut remembered = target.passwords.get(user, host, port);
        let mut last = None;
        for attempt in 1..=target.password_attempts {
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

    /// Runs keyboard-interactive exchanges until one logs in, up to
    /// [`SshTarget::password_attempts`]. Each exchange asks its prompts
    /// afresh.
    async fn keyboard_interactive(&mut self) -> Result<Step, SshError> {
        let mut last = None;
        for attempt in 1..=self.target.password_attempts {
            match self.keyboard_interactive_exchange(attempt).await? {
                Step::Failed(AuthOutcome::Refused, remaining) => {
                    let still_accepted = remaining
                        .as_ref()
                        .is_none_or(|methods| methods.contains(&MethodKind::KeyboardInteractive));
                    last = remaining;
                    if !still_accepted || self.handle.is_closed() {
                        break;
                    }
                }
                step => return Ok(step),
            }
        }
        Ok(Step::Failed(AuthOutcome::Refused, last))
    }

    /// One keyboard-interactive exchange: every round of prompts the Host
    /// sends until it decides.
    async fn keyboard_interactive_exchange(&mut self, attempt: u32) -> Result<Step, SshError> {
        let target = self.target;
        let mut response = within(
            target,
            self.timed_out,
            self.handle
                .authenticate_keyboard_interactive_start(&target.user, None),
        )
        .await??;
        let (user, host, port) = (&target.user, &target.host, target.port);
        // Only the first exchange answers from memory: if it fails, the
        // remembered password may be the reason, so the next one asks.
        let remembered = if attempt == 1 {
            target.passwords.get(user, host, port)
        } else {
            None
        };
        let mut typed_password = None;
        let mut round = 0;
        let mut cancelled = false;
        for _ in 0..MAX_ROUNDS {
            let (name, instructions, prompts) = match response {
                KeyboardInteractiveAuthResponse::Success => {
                    if let Some(password) = typed_password {
                        target.passwords.remember(user, host, port, password);
                    }
                    return Ok(Step::Success);
                }
                KeyboardInteractiveAuthResponse::Failure {
                    remaining_methods,
                    partial_success,
                } => {
                    if let (true, Some(password)) = (partial_success, typed_password) {
                        target.passwords.remember(user, host, port, password);
                    }
                    return Ok(match (partial_success, cancelled) {
                        (true, _) => Step::Partial(remaining_methods),
                        (false, true) => {
                            Step::Failed(AuthOutcome::Cancelled, Some(remaining_methods))
                        }
                        (false, false) => {
                            Step::Failed(AuthOutcome::Refused, Some(remaining_methods))
                        }
                    });
                }
                KeyboardInteractiveAuthResponse::InfoRequest {
                    name,
                    instructions,
                    prompts,
                } => (name, instructions, prompts),
            };
            // A round without prompts (PAM sends one before success) needs
            // no answers, and nothing to show.
            let all_password_prompts = prompts.iter().all(is_password_prompt);
            let answers = if prompts.is_empty() || cancelled {
                vec![String::new(); prompts.len()]
            } else if let (true, Some(password)) = (all_password_prompts, &remembered) {
                // The account's password, which the Client remembers.
                round += 1;
                vec![password.expose().to_owned(); prompts.len()]
            } else {
                round += 1;
                let request = KeyboardInteractiveRequest {
                    user: target.user.clone(),
                    host: target.host.clone(),
                    port: target.port,
                    name,
                    instructions,
                    prompts: prompts
                        .iter()
                        .map(|prompt| KeyboardInteractivePrompt {
                            text: prompt.prompt.clone(),
                            echo: prompt.echo,
                        })
                        .collect(),
                    round,
                    attempt,
                };
                match self.prompter.keyboard_interactive(&request).await {
                    Some(answers) if answers.len() == prompts.len() => {
                        if let Some(index) = prompts.iter().position(is_password_prompt) {
                            typed_password = Some(answers[index].clone());
                        }
                        answers
                            .iter()
                            .map(|answer| answer.expose().to_owned())
                            .collect()
                    }
                    // The protocol can't abandon an exchange midway: answer
                    // with nothing, which the Host refuses.
                    _ => {
                        cancelled = true;
                        vec![String::new(); prompts.len()]
                    }
                }
            };
            let reply = within(
                target,
                self.timed_out,
                self.handle
                    .authenticate_keyboard_interactive_respond(answers),
            )
            .await;
            response = match reply {
                Ok(Ok(response)) => response,
                // The user gave no answer: that is the outcome, whether or
                // not the Host's refusal arrives (a PAM failure delay can
                // outlast the timeout). Calling it a network error would
                // reconnect and ask the user again.
                Err(_) | Ok(Err(_)) if cancelled => {
                    return Ok(Step::Ended(AuthOutcome::Cancelled));
                }
                Ok(Err(error)) => return Err(error.into()),
                Err(error) => return Err(error),
            };
        }
        Err(russh::Error::Inconsistent.into())
    }

    /// Tries the keys and certificates the agent holds, or only those for
    /// the `wanted` keys, leaving out what was offered before.
    async fn agent(
        &mut self,
        socket: &AgentSocket,
        wanted: Option<&[PublicKey]>,
    ) -> Result<Step, SshError> {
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
        let identities: Vec<AgentIdentity> = identities
            .into_iter()
            .filter(|identity| {
                let key = match identity {
                    AgentIdentity::PublicKey { key, .. } => key.key_data(),
                    AgentIdentity::Certificate { certificate, .. } => certificate.public_key(),
                };
                wanted.is_none_or(|wanted| wanted.iter().any(|w| w.key_data() == key))
            })
            .collect();
        if identities.is_empty() {
            return Ok(Step::Failed(AuthOutcome::AgentEmpty, None));
        }
        let user = &self.target.user;
        let mut last = None;
        let mut step = Step::Skipped;
        for identity in identities {
            let new = match &identity {
                AgentIdentity::PublicKey { key, .. } => self.offered.key(key),
                AgentIdentity::Certificate { certificate, .. } => {
                    self.offered.certificate(certificate)
                }
            };
            if !new {
                continue;
            }
            step = Step::Failed(AuthOutcome::Refused, None);
            let result = match identity {
                AgentIdentity::PublicKey { key, .. } => {
                    let hash = self.rsa_hash().await?;
                    within(
                        self.target,
                        self.timed_out,
                        self.handle
                            .authenticate_publickey_with(user, key, hash, &mut agent),
                    )
                    .await?
                }
                AgentIdentity::Certificate { certificate, .. } => {
                    let hash = self.certificate_rsa_hash().await?;
                    within(
                        self.target,
                        self.timed_out,
                        self.handle.authenticate_certificate_with(
                            user,
                            certificate,
                            hash,
                            &mut agent,
                        ),
                    )
                    .await?
                }
            };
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
        Ok(match step {
            Step::Failed(outcome, _) => Step::Failed(outcome, last),
            step => step,
        })
    }

    /// The hash for RSA signatures: rsa-sha2-512 or -256, or SHA-1
    /// (`ssh-rsa`) for Hosts that announce neither.
    async fn certificate_rsa_hash(&self) -> Result<Option<russh::keys::HashAlg>, SshError> {
        if takes_rsa_sha2_certificates(self.server_id) {
            self.rsa_hash().await
        } else {
            Ok(None)
        }
    }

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

/// Whether the Host takes RSA certificates signed with SHA-2
/// (`rsa-sha2-512-cert-v01@openssh.com`). OpenSSH before 7.8 announces
/// rsa-sha2 for plain keys but refuses it for certificates, so `ssh`
/// falls back to `ssh-rsa-cert-v01` there; so does neno.
fn takes_rsa_sha2_certificates(server_id: &str) -> bool {
    let Some((_, version)) = server_id.split_once("OpenSSH_") else {
        return true;
    };
    let mut numbers = version
        .split(|c: char| !c.is_ascii_digit())
        .map(|n| n.parse::<u32>().unwrap_or(0));
    let major = numbers.next().unwrap_or(0);
    let minor = numbers.next().unwrap_or(0);
    (major, minor) >= (7, 8)
}

/// Runs one network step within the target's connect timeout.
async fn within<T>(
    target: &SshTarget,
    timed_out: &(dyn Fn() -> SshError + Sync),
    step: impl Future<Output = T>,
) -> Result<T, SshError> {
    tokio::time::timeout(target.connect_timeout, step)
        .await
        .map_err(|_| timed_out())
}

/// Whether `certificate` is for `key`.
fn certifies(certificate: &Certificate, key: &PrivateKey) -> bool {
    certificate.public_key() == key.public_key().key_data()
}

/// Whether a keyboard-interactive prompt asks for the account's password
/// (`Password: `, `alice@host's password: `), which the Client may answer
/// from memory. Anything else, such as a one-time code, is always asked.
fn is_password_prompt(prompt: &Prompt) -> bool {
    let text = prompt.prompt.trim().trim_end_matches(':').trim_end();
    let text = text.to_lowercase();
    !prompt.echo
        && (text == "password"
            || text.ends_with("'s password")
            || text.starts_with("password for "))
}

fn unavailable(why: String) -> Step {
    Step::Failed(AuthOutcome::AgentUnavailable(why), None)
}
