//! Connecting to a Host: TCP, the SSH handshake with neno's own host-key
//! check, then authentication (`auth.rs`).

use std::borrow::Cow;
use std::fmt;
use std::net::Shutdown;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use russh::client::{self, ChannelOpenHandle, Handle, Msg, Session};
use russh::keys::{Algorithm, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, Disconnect, SshId};
use tokio::net::TcpStream;
use tokio::sync::watch;

use super::auth::{AgentSocket, AuthAttempt, AuthMethod, Login, Offered, PASSWORD_ATTEMPTS};
use super::known_hosts::{
    ChangedHostKey, HostKeyCheck, KnownHosts, KnownHostsFiles, NewHostKey, RevokedHostKey,
};
use super::passwords::Passwords;
use super::prompter::{HostKeyDecision, Prompter};

/// The identification neno sends, such as `SSH-2.0-neno_0.0.1`.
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
    /// The passwords the Client remembers: by default the Client's own
    /// store ([`Passwords::client`]), shared by every target.
    pub passwords: Passwords,
    /// How many passwords (or keyboard-interactive exchanges) to try before
    /// giving up on that method: `NumberOfPasswordPrompts`, by default
    /// [`PASSWORD_ATTEMPTS`].
    pub password_attempts: u32,
}

impl SshTarget {
    /// A target that authenticates with the ssh-agent from `SSH_AUTH_SOCK`,
    /// with a 15 s connect timeout, a keepalive every 15 s, and the
    /// Client's password store.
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
            passwords: Passwords::client(),
            password_attempts: PASSWORD_ATTEMPTS,
        }
    }

    /// The name the host key is looked up under.
    pub fn host_key_name(&self) -> &str {
        self.host_key_alias.as_deref().unwrap_or(&self.host)
    }

    pub(super) fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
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
    /// The Host accepts only authentication methods neno doesn't support,
    /// such as Kerberos/GSSAPI (`gssapi-with-mic`) or host-based logins.
    #[error("{}", unsupported_message(user, host, methods))]
    AuthenticationNotSupported {
        /// The remote account.
        user: String,
        /// The Host's address.
        host: String,
        /// The methods the Host accepts (as SSH names), none of which
        /// neno can use.
        methods: Vec<String>,
        /// What was tried before, in order.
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

fn unsupported_message(user: &str, host: &str, methods: &[String]) -> String {
    if methods.is_empty() {
        return format!("{user}@{host} offers no authentication method neno supports");
    }
    let described: Vec<String> = methods
        .iter()
        .map(|method| match method.as_str() {
            "gssapi-with-mic" => "Kerberos/GSSAPI (gssapi-with-mic)".to_owned(),
            "hostbased" => "host-based authentication (hostbased)".to_owned(),
            other => other.to_owned(),
        })
        .collect();
    format!(
        "{user}@{host} accepts only {}, which neno does not support",
        described.join(", ")
    )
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

    /// Closes the connection at once, without a word to the Host: for a
    /// link that stopped answering. Every channel on it ends.
    pub fn shut_down(&self) {
        let _ = self.socket.shutdown(Shutdown::Both);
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
    connect_reporting(target, prompter, &|| {}).await
}

/// Like [`connect`], calling `authenticating` once the Host's key is
/// accepted and the login starts.
pub(crate) async fn connect_reporting(
    target: &SshTarget,
    prompter: Arc<dyn Prompter>,
    authenticating: &(dyn Fn() + Send + Sync),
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
    let server_id = Arc::new(OnceLock::new());
    let handler = ClientHandler {
        host: target.host_key_name().to_owned(),
        port: target.port,
        known_hosts,
        prompter: prompter.clone(),
        asking,
        server_id: server_id.clone(),
    };
    let mut handle = tokio::select! {
        handle = client::connect_stream(config, stream, handler) => handle?,
        () = network_deadline(asking_watch, target.connect_timeout) => return Err(timed_out()),
    };
    authenticating();
    Login {
        handle: &mut handle,
        target,
        prompter: &*prompter,
        timed_out: &timed_out,
        server_id: server_id.get().map_or("", String::as_str),
        offered: Offered::default(),
    }
    .authenticate()
    .await?;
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

/// russh's callbacks for one connection.
pub(super) struct ClientHandler {
    host: String,
    port: u16,
    known_hosts: KnownHosts,
    prompter: Arc<dyn Prompter>,
    /// True while the user is being asked something.
    asking: watch::Sender<bool>,
    /// The Host's identification string (`SSH-2.0-OpenSSH_9.6p1 …`), once
    /// the handshake is done.
    server_id: Arc<OnceLock<String>>,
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

    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        _names: &russh::Names,
        session: &mut Session,
    ) -> Result<(), SshError> {
        let id = String::from_utf8_lossy(session.remote_sshid()).into_owned();
        let _ = self.server_id.set(id);
        Ok(())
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
