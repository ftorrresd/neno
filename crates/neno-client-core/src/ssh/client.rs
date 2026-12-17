//! Connecting to a Host: TCP, the SSH handshake with neno's own host-key
//! check, and authentication with key files or an ssh-agent.

use std::borrow::Cow;
use std::fmt;
use std::future::Future;
use std::net::Shutdown;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, AuthResult, ChannelOpenHandle, Handle, Msg, Session};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::keys::{Algorithm, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, Disconnect, SshId};
use tokio::net::TcpStream;
use tokio::sync::watch;

use super::key_file::{KeyFileError, load_private_key, public_key_of};
use super::known_hosts::{
    ChangedHostKey, HostKeyCheck, KnownHosts, KnownHostsFiles, NewHostKey, RevokedHostKey,
};
use super::prompter::{HostKeyDecision, Prompter};

/// The identification neno sends, such as `SSH-2.0-neno_0.1.0`.
const CLIENT_ID: &str = concat!("SSH-2.0-neno_", env!("CARGO_PKG_VERSION"));

/// Where and how to connect.
#[derive(Clone, Debug)]
pub struct SshTarget {
    /// The address or name to connect to (`HostName`).
    pub host: String,
    /// The SSH port.
    pub port: u16,
    /// The remote account.
    pub user: String,
    /// The name to look the host key up under instead of `host`
    /// (`HostKeyAlias`).
    pub host_key_alias: Option<String>,
    /// Authentication methods, tried in order until one succeeds.
    pub auth: Vec<AuthMethod>,
    /// The known_hosts files to check the host key against.
    pub known_hosts: KnownHostsFiles,
    /// The limit for each network step: the TCP connection, the handshake,
    /// each authentication request. Time spent waiting for the user's
    /// answers doesn't count.
    pub connect_timeout: Duration,
    /// Send an SSH keepalive after this long without traffic.
    pub keepalive_interval: Option<Duration>,
    /// Close the connection after this many unanswered keepalives.
    pub keepalive_max: usize,
}

impl SshTarget {
    /// A target that authenticates with the ssh-agent from `SSH_AUTH_SOCK`,
    /// with a 15 s connect timeout and a keepalive every 15 s.
    pub fn new(
        host: impl Into<String>,
        port: u16,
        user: impl Into<String>,
        known_hosts: KnownHostsFiles,
    ) -> SshTarget {
        SshTarget {
            host: host.into(),
            port,
            user: user.into(),
            host_key_alias: None,
            auth: vec![AuthMethod::Agent(AgentSocket::Env)],
            known_hosts,
            connect_timeout: Duration::from_secs(15),
            keepalive_interval: Some(Duration::from_secs(15)),
            keepalive_max: 3,
        }
    }

    /// The name the host key is looked up under.
    pub fn host_key_name(&self) -> &str {
        self.host_key_alias.as_deref().unwrap_or(&self.host)
    }

    fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// One way to authenticate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthMethod {
    /// Every key an ssh-agent holds, except keys already offered by an
    /// earlier method. The agent is never forwarded.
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
    /// [`Prompter`].
    KeyFile(PathBuf),
}

/// Where the ssh-agent listens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentSocket {
    /// The socket named by `SSH_AUTH_SOCK`, read when connecting.
    Env,
    /// This socket (`IdentityAgent`).
    Path(PathBuf),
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
pub enum AuthOutcome {
    /// The Host refused it (for the agent: every key it holds).
    Refused,
    /// The key file couldn't be used.
    KeyFile(KeyFileError),
    /// No ssh-agent could be reached.
    AgentUnavailable(String),
    /// The ssh-agent holds no keys (for [`AuthMethod::AgentKeys`]: none of
    /// those key files' keys).
    AgentEmpty,
}

impl fmt::Display for AuthAttempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.outcome {
            AuthOutcome::Refused => write!(f, "{}: refused by the Host", self.method),
            AuthOutcome::KeyFile(error) => write!(f, "{}: {error}", self.method),
            AuthOutcome::AgentUnavailable(why) => write!(f, "{}: {why}", self.method),
            AuthOutcome::AgentEmpty => match self.method {
                AuthMethod::AgentKeys { .. } => {
                    write!(f, "{}: holds none of their keys", self.method)
                }
                _ => write!(f, "{}: holds no keys", self.method),
            },
        }
    }
}

/// Why a connection failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SshError {
    /// The TCP connection failed.
    #[error("cannot connect to {address}: {source}")]
    Connect {
        /// `host:port`.
        address: String,
        /// The I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A network step took longer than [`SshTarget::connect_timeout`].
    #[error("{address} did not answer within {} s", timeout.as_secs_f32())]
    Timeout {
        /// `host:port`.
        address: String,
        /// The limit.
        timeout: Duration,
    },
    /// The Host presented a new host key and the user didn't trust it.
    #[error(
        "the host key of {} ({} {}) was not trusted",
        .0.known_hosts_name(), .0.algorithm(), .0.fingerprint()
    )]
    HostKeyNotTrusted(Box<NewHostKey>),
    /// The Host's key differs from the one a known_hosts file holds. The
    /// connection stays refused until the user trusts the new key with
    /// [`KnownHosts::trust`].
    #[error("{}", changed_message(.0))]
    HostKeyChanged(Box<ChangedHostKey>),
    /// The Host's key is listed as `@revoked`.
    #[error(
        "the host key of {} ({}) is revoked in {} line {}; neno will not connect",
        super::known_hosts_name(&.0.host, .0.port), .0.fingerprint(),
        .0.line.path.display(), .0.line.line
    )]
    HostKeyRevoked(Box<RevokedHostKey>),
    /// A trusted host key couldn't be recorded in neno's own file.
    #[error("cannot record the host key in {}: {source}", path.display())]
    KnownHostsWrite {
        /// neno's known_hosts file.
        path: PathBuf,
        /// The I/O error.
        #[source]
        source: std::io::Error,
    },
    /// Every authentication method failed.
    #[error(
        "{user}@{host} refused every authentication method: {}",
        attempts_message(attempts)
    )]
    AuthenticationFailed {
        /// The remote account.
        user: String,
        /// The Host's address.
        host: String,
        /// What was tried, in order.
        attempts: Vec<AuthAttempt>,
    },
    /// An SSH protocol or transport error.
    #[error("SSH: {0}")]
    Ssh(#[from] russh::Error),
}

fn changed_message(changed: &ChangedHostKey) -> String {
    let lines: Vec<String> = changed
        .outdated
        .iter()
        .map(|line| format!("{} line {}", line.path.display(), line.line))
        .collect();
    let mut message = format!(
        "the host key of {} has changed: it is now {} {}, but {} holds a different key. \
         Someone could be intercepting the connection, or the Host was reinstalled; \
         neno connects only once you trust the new key",
        changed.known_hosts_name(),
        changed.key.algorithm(),
        changed.fingerprint(),
        lines.join(" and "),
    );
    if let Some(advice) = changed.ssh_keygen_advice() {
        message.push_str(". ");
        message.push_str(&advice);
    }
    message
}

fn attempts_message(attempts: &[AuthAttempt]) -> String {
    if attempts.is_empty() {
        return "no methods were configured".to_owned();
    }
    attempts
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// An authenticated SSH connection to a Host. One connection carries every
/// channel to that Host. Dropping it closes the connection.
pub struct SshConnection {
    handle: Handle<ClientHandler>,
    socket: std::net::TcpStream,
}

/// What a command run with [`SshConnection::exec`] produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecOutput {
    /// Its standard output.
    pub stdout: Vec<u8>,
    /// Its standard error.
    pub stderr: Vec<u8>,
    /// Its exit status, if it exited normally.
    pub exit_status: Option<u32>,
    /// The signal that ended it, if one did.
    pub exit_signal: Option<String>,
}

impl SshConnection {
    /// Runs `command` through the remote account's login shell, on a
    /// non-PTY channel, and collects its output.
    pub async fn exec(&self, command: &str) -> Result<ExecOutput, SshError> {
        let mut channel = self.open_session_channel().await?;
        channel.exec(true, command).await?;
        let mut output = ExecOutput::default();
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } => output.stdout.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, ext: 1 } => output.stderr.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => output.exit_status = Some(exit_status),
                ChannelMsg::ExitSignal { signal_name, .. } => {
                    output.exit_signal = Some(format!("{signal_name:?}"))
                }
                ChannelMsg::Failure => return Err(russh::Error::RequestDenied.into()),
                _ => {}
            }
        }
        Ok(output)
    }

    /// Opens a session channel, for exec requests that stream (installing
    /// `neno-server`, the bridge, Transfers).
    pub async fn open_session_channel(&self) -> Result<Channel<Msg>, SshError> {
        Ok(self.handle.channel_open_session().await?)
    }

    /// Whether the connection has closed.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Closes the connection politely, waiting up to two seconds for the
    /// Host to see it.
    pub async fn disconnect(mut self) -> Result<(), SshError> {
        self.handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await?;
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut self.handle).await;
        Ok(())
    }
}

impl Drop for SshConnection {
    fn drop(&mut self) {
        // Ends the session task even if the peer has gone silent.
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

impl fmt::Debug for SshConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshConnection")
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

/// Connects to `target`, checks its host key with neno's own known_hosts
/// handling, and authenticates. `prompter` answers the questions on the
/// way: whether to trust a new host key, and key passphrases.
pub async fn connect(
    target: &SshTarget,
    prompter: Arc<dyn Prompter>,
) -> Result<SshConnection, SshError> {
    let address = target.address();
    let timed_out = || SshError::Timeout {
        address: address.clone(),
        timeout: target.connect_timeout,
    };
    let known_hosts = KnownHosts::new(target.known_hosts.clone());
    let known_algorithms = known_hosts.known_algorithms(target.host_key_name(), target.port);

    let stream = tokio::time::timeout(
        target.connect_timeout,
        TcpStream::connect((target.host.as_str(), target.port)),
    )
    .await
    .map_err(|_| timed_out())?
    .map_err(|source| SshError::Connect {
        address: address.clone(),
        source,
    })?;
    let _ = stream.set_nodelay(true);
    // Keep a second handle on the socket, so that a timed-out or dropped
    // connection can be shut down even while russh's task waits on it.
    let socket = stream.into_std().map_err(russh::Error::from)?;
    let guard = SocketGuard(Some(socket.try_clone().map_err(russh::Error::from)?));
    let stream = TcpStream::from_std(socket).map_err(russh::Error::from)?;

    let mut preferred = russh::Preferred::default();
    preferred.key = Cow::Owned(prefer_known_types(&known_algorithms, &preferred.key));
    let config = Arc::new(client::Config {
        client_id: SshId::Standard(Cow::Borrowed(CLIENT_ID)),
        preferred,
        nodelay: true,
        keepalive_interval: target.keepalive_interval,
        keepalive_max: target.keepalive_max,
        ..Default::default()
    });
    let (asking, asking_watch) = watch::channel(false);
    let handler = ClientHandler {
        host: target.host_key_name().to_owned(),
        port: target.port,
        known_hosts,
        prompter: prompter.clone(),
        asking,
    };
    let mut handle = tokio::select! {
        handle = client::connect_stream(config, stream, handler) => handle?,
        () = network_deadline(asking_watch, target.connect_timeout) => return Err(timed_out()),
    };
    authenticate(&mut handle, target, &*prompter, &timed_out).await?;
    Ok(SshConnection {
        handle,
        socket: guard.disarm(),
    })
}

/// Shuts the socket down when dropped, unless disarmed.
struct SocketGuard(Option<std::net::TcpStream>);

impl SocketGuard {
    fn disarm(mut self) -> std::net::TcpStream {
        self.0.take().expect("armed")
    }
}

impl Drop for SocketGuard {
    fn drop(&mut self) {
        if let Some(socket) = &self.0 {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

/// Resolves after `limit` without the user being asked anything; the clock
/// stops while a question is open and starts afresh after the answer.
async fn network_deadline(mut asking: watch::Receiver<bool>, limit: Duration) {
    loop {
        if *asking.borrow_and_update() {
            if asking.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
            continue;
        }
        tokio::select! {
            () = tokio::time::sleep(limit) => return,
            changed = asking.changed() => {
                if changed.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        }
    }
}

/// The host-key types to ask for, with the types known for this Host first
/// (any RSA signature algorithm counts for a known RSA key).
fn prefer_known_types(known: &[Algorithm], defaults: &[Algorithm]) -> Vec<Algorithm> {
    let is_rsa = |algorithm: &Algorithm| matches!(algorithm, Algorithm::Rsa { .. });
    let is_known = |offered: &Algorithm| {
        known
            .iter()
            .any(|k| k == offered || (is_rsa(k) && is_rsa(offered)))
    };
    let (first, rest): (Vec<Algorithm>, Vec<Algorithm>) = defaults
        .iter()
        .cloned()
        .partition(|offered| is_known(offered));
    first.into_iter().chain(rest).collect()
}

async fn authenticate(
    handle: &mut Handle<ClientHandler>,
    target: &SshTarget,
    prompter: &dyn Prompter,
    timed_out: &dyn Fn() -> SshError,
) -> Result<(), SshError> {
    let mut attempts = Vec::new();
    // Like ssh, never offer a key twice: a key the agent offered isn't
    // loaded from its file again (which could ask for its passphrase).
    let mut offered: Vec<PublicKey> = Vec::new();
    for method in &target.auth {
        let outcome = match method {
            AuthMethod::Agent(socket) => {
                agent_login(handle, target, socket, None, &mut offered, timed_out).await?
            }
            AuthMethod::AgentKeys { socket, key_files } => {
                let wanted: Vec<PublicKey> = key_files
                    .iter()
                    .filter_map(|path| public_key_of(path))
                    .collect();
                agent_login(
                    handle,
                    target,
                    socket,
                    Some(&wanted),
                    &mut offered,
                    timed_out,
                )
                .await?
            }
            AuthMethod::KeyFile(path)
                if public_key_of(path).is_some_and(|key| holds(&offered, &key)) =>
            {
                continue;
            }
            AuthMethod::KeyFile(path) => match load_private_key(path, prompter).await {
                Err(error) => Some(AuthOutcome::KeyFile(error)),
                Ok(key) => {
                    offered.push(key.public_key().clone());
                    let hash = within(target, timed_out, handle.best_supported_rsa_hash())
                        .await??
                        .flatten();
                    let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                    let result = within(
                        target,
                        timed_out,
                        handle.authenticate_publickey(&target.user, key),
                    )
                    .await??;
                    (!result.success()).then_some(AuthOutcome::Refused)
                }
            },
        };
        match outcome {
            None => return Ok(()),
            Some(outcome) => attempts.push(AuthAttempt {
                method: method.clone(),
                outcome,
            }),
        }
    }
    Err(SshError::AuthenticationFailed {
        user: target.user.clone(),
        host: target.address(),
        attempts,
    })
}

/// Whether `keys` holds `key`.
fn holds(keys: &[PublicKey], key: &PublicKey) -> bool {
    keys.iter().any(|held| held.key_data() == key.key_data())
}

/// Tries the keys the agent holds, or only those of them that are
/// `wanted`, skipping keys already `offered` (and adding the ones it
/// offers). `None` means logged in.
async fn agent_login(
    handle: &mut Handle<ClientHandler>,
    target: &SshTarget,
    socket: &AgentSocket,
    wanted: Option<&[PublicKey]>,
    offered: &mut Vec<PublicKey>,
    timed_out: &dyn Fn() -> SshError,
) -> Result<Option<AuthOutcome>, SshError> {
    let path = match socket {
        AgentSocket::Path(path) => path.clone(),
        AgentSocket::Env => match std::env::var_os("SSH_AUTH_SOCK") {
            Some(path) if !path.is_empty() => PathBuf::from(path),
            _ => {
                return Ok(Some(AuthOutcome::AgentUnavailable(
                    "SSH_AUTH_SOCK is not set".to_owned(),
                )));
            }
        },
    };
    let mut agent = match AgentClient::connect_uds(&path).await {
        Ok(agent) => agent,
        Err(error) => {
            return Ok(Some(AuthOutcome::AgentUnavailable(format!(
                "cannot connect to {}: {error}",
                path.display()
            ))));
        }
    };
    if let Some(binding) = handle.agent_session_binding() {
        // Lets the agent use destination-constrained keys. Older agents
        // don't know the extension; that's fine.
        let _ = agent.bind_session(binding, false).await;
    }
    let identities = match agent.request_identities().await {
        Ok(identities) => identities,
        Err(error) => {
            return Ok(Some(AuthOutcome::AgentUnavailable(format!(
                "cannot list its keys: {error}"
            ))));
        }
    };
    let keys: Vec<_> = identities
        .into_iter()
        .filter_map(|identity| match identity {
            AgentIdentity::PublicKey { key, .. } => Some(key),
            // Certificates in the agent come with ticket M12.
            AgentIdentity::Certificate { .. } => None,
        })
        .collect();
    let keys: Vec<PublicKey> = keys
        .into_iter()
        .filter(|key| wanted.is_none_or(|wanted| holds(wanted, key)))
        .collect();
    if keys.is_empty() {
        return Ok(Some(AuthOutcome::AgentEmpty));
    }
    for key in keys {
        if holds(offered, &key) {
            continue;
        }
        offered.push(key.clone());
        let hash = within(target, timed_out, handle.best_supported_rsa_hash())
            .await??
            .flatten();
        let result = within(
            target,
            timed_out,
            handle.authenticate_publickey_with(&target.user, key, hash, &mut agent),
        )
        .await?;
        // An agent that won't sign with one key (a confirmation declined,
        // say) doesn't stop the others from being tried.
        if matches!(result, Ok(AuthResult::Success)) {
            return Ok(None);
        }
        if handle.is_closed() {
            return Err(russh::Error::Disconnect.into());
        }
    }
    Ok(Some(AuthOutcome::Refused))
}

async fn within<T>(
    target: &SshTarget,
    timed_out: &dyn Fn() -> SshError,
    step: impl Future<Output = T>,
) -> Result<T, SshError> {
    tokio::time::timeout(target.connect_timeout, step)
        .await
        .map_err(|_| timed_out())
}

/// russh's callbacks for one connection.
struct ClientHandler {
    host: String,
    port: u16,
    known_hosts: KnownHosts,
    prompter: Arc<dyn Prompter>,
    /// True while the user is being asked something.
    asking: watch::Sender<bool>,
}

impl client::Handler for ClientHandler {
    type Error = SshError;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, SshError> {
        let key = key.public_key();
        match self.known_hosts.check(&self.host, self.port, &key) {
            HostKeyCheck::Known => Ok(true),
            HostKeyCheck::Revoked(revoked) => Err(SshError::HostKeyRevoked(Box::new(revoked))),
            HostKeyCheck::Changed(changed) => Err(SshError::HostKeyChanged(Box::new(changed))),
            HostKeyCheck::New(new) => {
                self.asking.send_replace(true);
                let decision = self.prompter.confirm_new_host_key(&new).await;
                self.asking.send_replace(false);
                if decision != HostKeyDecision::Trust {
                    return Err(SshError::HostKeyNotTrusted(Box::new(new)));
                }
                self.known_hosts
                    .trust(&self.host, self.port, &key)
                    .map_err(|source| SshError::KnownHostsWrite {
                        path: self.known_hosts.files().neno.clone(),
                        source,
                    })?;
                Ok(true)
            }
        }
    }

    // The Host may not open channels towards the Client: no agent
    // forwarding, no port forwarding, no X11. Dropping `reply` rejects.

    async fn server_channel_open_agent_forward(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), SshError> {
        drop(reply);
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), SshError> {
        drop(reply);
        Ok(())
    }

    async fn server_channel_open_forwarded_streamlocal(
        &mut self,
        _channel: Channel<Msg>,
        _socket_path: &str,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), SshError> {
        drop(reply);
        Ok(())
    }

    async fn server_channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), SshError> {
        drop(reply);
        Ok(())
    }

    async fn server_channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _host_to_connect: &str,
        _port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), SshError> {
        drop(reply);
        Ok(())
    }

    async fn server_channel_open_direct_streamlocal(
        &mut self,
        _channel: Channel<Msg>,
        _socket_path: &str,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), SshError> {
        drop(reply);
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        _channel: Channel<Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), SshError> {
        drop(reply);
        Ok(())
    }
}
