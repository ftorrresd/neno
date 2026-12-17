//! A Host's Sessions, each through the bridge of its own Release.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use neno_proto::release::compare;
use tokio::sync::Mutex as AsyncMutex;

use super::{Availability, ClientRelease, Plan, UpdateAnswers, UpdateDecision};
use crate::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeError, BridgeOptions, Launcher, NewSession,
    SessionSummary,
};
use crate::diagnostics::LogoutReport;
use crate::install::{
    InstallError, InstallOptions, InstalledRelease, ensure_installed, ensure_installed_after, probe,
};
use crate::ssh::SshConnection;

use super::answers::AnswersError;

/// How to use a Host's Releases.
#[derive(Clone, Debug)]
pub struct HostSessionsOptions {
    /// This Client's Release and the oldest `neno-server` it supports.
    pub client: ClientRelease,
    /// How to install the Client's Release.
    pub install: InstallOptions,
    /// How to run bridges.
    pub bridge: BridgeOptions,
    /// The state file with the user's answers to Update questions
    /// ([`UpdateAnswers::default_path`]). `None`: nothing is remembered, so
    /// the question comes back on every connect.
    pub answers: Option<PathBuf>,
}

/// Why something about a Host's Releases or Sessions failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReleaseError {
    /// Installing the Client's Release failed, or the Host couldn't be
    /// probed.
    #[error(transparent)]
    Install(#[from] InstallError),
    /// A bridge failed or refused.
    #[error(transparent)]
    Bridge(#[from] BridgeError),
    /// The Host must be Updated first: its newest Release is older than
    /// this Client supports.
    #[error(
        "neno-server {installed} on this Host is older than this neno supports \
         ({oldest_supported} or newer); Update it to {update_to} to use the Host"
    )]
    UpdateRequired {
        /// The newest Release on the Host.
        installed: String,
        /// The oldest Release the Client supports.
        oldest_supported: String,
        /// The Client's Release.
        update_to: String,
    },
    /// The Session runs on a Release this Client can't attach.
    #[error("Session {session_id} {availability}")]
    NotAttachable {
        /// The Session.
        session_id: String,
        /// Why not.
        availability: Availability,
    },
    /// There is no such Session on the Host.
    #[error("there is no Session {session_id} on this Host")]
    NoSuchSession {
        /// The Session.
        session_id: String,
    },
    /// A Release's bridge said it is another Release: its directory on the
    /// Host holds the wrong binary.
    #[error("the neno-server installed as Release {expected} says it is {reported}")]
    WrongRelease {
        /// The Release whose bridge was started.
        expected: String,
        /// What it said.
        reported: String,
    },
    /// The answers to Update questions couldn't be saved.
    #[error(transparent)]
    Answers(#[from] AnswersError),
}

/// What is known about the Host's Releases.
#[derive(Debug)]
struct State {
    installed: Vec<String>,
    decision: UpdateDecision,
    release_for_new_sessions: Option<String>,
    /// The Release each Session runs on, as last listed or created.
    releases_of: HashMap<String, String>,
}

/// A Host's Sessions, each served by the bridge of the Release it runs on,
/// over the Host's one SSH connection. See the [module docs](super).
///
/// [`HostSessions::open`] probes the Host's Releases, decides what to do
/// about them ([`ClientRelease::plan`]), installs the Client's own Release
/// when that needs no question, and starts the bridge of the Release new
/// Sessions use. Bridges of other Releases start when one of their Sessions
/// is attached, renamed or terminated. Every method takes `&self`; share it
/// between the Connection's Tabs.
pub struct HostSessions {
    connection: Arc<SshConnection>,
    host: String,
    options: HostSessionsOptions,
    root: String,
    state: Mutex<State>,
    bridges: AsyncMutex<HashMap<String, Arc<Bridge>>>,
}

impl std::fmt::Debug for HostSessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostSessions")
            .field("host", &self.host)
            .field("root", &self.root)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl HostSessions {
    /// Sets up the Host named `host` (its config entry, or ssh_config
    /// alias, which keys the remembered answers) behind `connection`. Fails
    /// as installing does, or when the bridge new Sessions use can't start.
    /// A Host that must be Updated opens with [`UpdateDecision::Required`]
    /// and no bridge: only [`HostSessions::update`] works then.
    pub async fn open(
        connection: Arc<SshConnection>,
        host: &str,
        options: HostSessionsOptions,
    ) -> Result<HostSessions, ReleaseError> {
        let answers = options
            .answers
            .as_deref()
            .and_then(|path| UpdateAnswers::load(path).ok())
            .unwrap_or_default();
        let client = &options.client;
        let probe = probe(&connection, client.release_id(), &options.install).await?;
        let root = probe.root.clone();
        let Plan {
            decision,
            install_own,
            release_for_new_sessions,
        } = client.plan(&probe.installed, answers.get(host));
        let mut installed = probe.installed.clone();
        if install_own {
            installed =
                ensure_installed_after(&connection, client.server(), &options.install, probe)
                    .await?
                    .releases;
        }
        let sessions = HostSessions {
            connection,
            host: host.to_owned(),
            options,
            root,
            state: Mutex::new(State {
                installed,
                decision,
                release_for_new_sessions,
                releases_of: HashMap::new(),
            }),
            bridges: AsyncMutex::new(HashMap::new()),
        };
        if sessions.release_for_new_sessions().is_some() {
            sessions.bridge().await?;
            sessions.clean_up().await;
        }
        Ok(sessions)
    }

    /// The Host's name.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// This Client's Release.
    pub fn client(&self) -> &ClientRelease {
        &self.options.client
    }

    /// Whether the user has an Update to decide about.
    pub fn decision(&self) -> UpdateDecision {
        self.state().decision.clone()
    }

    /// The Release new Sessions use; `None` while the Host must be Updated.
    pub fn release_for_new_sessions(&self) -> Option<String> {
        self.state().release_for_new_sessions.clone()
    }

    /// The Releases installed on the Host, as last seen, sorted.
    pub fn installed_releases(&self) -> Vec<String> {
        self.state().installed.clone()
    }

    /// Whether this Client can attach a Session that runs on `release`.
    pub fn availability(&self, release: &str) -> Availability {
        self.options.client.availability(release)
    }

    /// Updates the Host: installs this Client's Release next to the others
    /// (if it isn't there yet). Running Sessions stay on their Releases;
    /// new Sessions use the new one. Works at any time, asked or not, and
    /// forgets any earlier "no" for this Host. Then deletes the Releases no
    /// Session uses any more.
    pub async fn update(&self) -> Result<InstalledRelease, ReleaseError> {
        let client = &self.options.client;
        let installed =
            ensure_installed(&self.connection, client.server(), &self.options.install).await?;
        {
            let mut state = self.state();
            state.installed = installed.releases.clone();
            state.decision = UpdateDecision::UpToDate;
            state.release_for_new_sessions = Some(client.release_id().to_owned());
        }
        if let Some(path) = &self.options.answers {
            UpdateAnswers::update(path, |answers| answers.forget(&self.host))?;
        }
        self.bridge().await?;
        self.clean_up().await;
        Ok(installed)
    }

    /// Records that the user declined the Update offered, and whether they
    /// said "don't ask again for this Host". Everything stays on the
    /// Host's Release, new Sessions included. An Update that is required
    /// can't be declined.
    pub async fn decline_update(&self, never_ask: bool) -> Result<(), ReleaseError> {
        let (installed, update_to) = match self.decision() {
            UpdateDecision::UpToDate => return Ok(()),
            UpdateDecision::Required {
                installed,
                update_to,
                oldest_supported,
            } => {
                return Err(ReleaseError::UpdateRequired {
                    installed,
                    oldest_supported,
                    update_to,
                });
            }
            UpdateDecision::Ask {
                installed,
                update_to,
            }
            | UpdateDecision::Declined {
                installed,
                update_to,
                ..
            } => (installed, update_to),
        };
        let mut never_ask = never_ask;
        if let Some(path) = &self.options.answers {
            UpdateAnswers::update(path, |answers| {
                answers.decline(&self.host, &update_to, never_ask);
                never_ask = answers.get(&self.host).is_some_and(|a| a.never_ask);
            })?;
        }
        self.state().decision = UpdateDecision::Declined {
            installed,
            update_to,
            never_ask,
        };
        Ok(())
    }

    /// The bridge of the Release new Sessions use (started if needed). It
    /// lists every Session and reports storage.
    pub async fn bridge(&self) -> Result<Arc<Bridge>, ReleaseError> {
        let release = self.release_for_new_sessions();
        match release {
            Some(release) => self.bridge_of(&release).await,
            None => Err(self.update_required()),
        }
    }

    /// The bridge of `release`, started if it isn't running.
    pub async fn bridge_of(&self, release: &str) -> Result<Arc<Bridge>, ReleaseError> {
        let mut bridges = self.bridges.lock().await;
        if let Some(bridge) = bridges.get(release).filter(|bridge| !bridge.is_closed()) {
            return Ok(bridge.clone());
        }
        let launcher = Launcher::Ssh {
            connection: self.connection.clone(),
            server_path: format!("{}/releases/{release}/neno-server", self.root),
        };
        let bridge = Bridge::start(launcher, self.options.bridge.clone()).await?;
        if bridge.server().release_id != release {
            return Err(ReleaseError::WrongRelease {
                expected: release.to_owned(),
                reported: bridge.server().release_id.clone(),
            });
        }
        let bridge = Arc::new(bridge);
        bridges.insert(release.to_owned(), bridge.clone());
        Ok(bridge)
    }

    /// Every Session on the Host, oldest first, whatever its Release; see
    /// [`HostSessions::availability`] for which can be attached.
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>, ReleaseError> {
        let sessions = self.bridge().await?.list_sessions().await?;
        let mut state = self.state();
        state.releases_of = sessions
            .iter()
            .map(|session| (session.session_id.clone(), session.release_id.clone()))
            .collect();
        Ok(sessions)
    }

    /// The Sessions that didn't survive while the Host kept running (at a
    /// logout, typically), with what `neno-server doctor` finds on the
    /// Host; `None` if there are none. Asks the bridge of the Release new
    /// Sessions use, which lists every Session whatever its Release.
    pub async fn logout_report(&self) -> Result<Option<LogoutReport>, ReleaseError> {
        Ok(self.bridge().await?.logout_report().await?)
    }

    /// Starts a new Session on the Release new Sessions use.
    pub async fn create_session(&self, new: &NewSession) -> Result<SessionSummary, ReleaseError> {
        let session = self.bridge().await?.create_session(new).await?;
        self.state()
            .releases_of
            .insert(session.session_id.clone(), session.release_id.clone());
        Ok(session)
    }

    /// Attaches a Session through the bridge of its own Release. Refused
    /// when this Client can't attach that Release ([`Availability`]).
    pub async fn attach(
        &self,
        session_id: &str,
        options: AttachOptions,
    ) -> Result<AttachedSession, ReleaseError> {
        let bridge = self.attach_bridge(session_id).await?;
        let attached = bridge.attach(session_id, options).await;
        self.forget_on_error(session_id, attached)
    }

    /// Attaches `session` again (after a detach, or a dropped link) through
    /// the bridge of its own Release.
    pub async fn reattach(&self, session: &mut AttachedSession) -> Result<(), ReleaseError> {
        let session_id = session.session_id().to_owned();
        let bridge = self.attach_bridge(&session_id).await?;
        let attached = bridge.reattach(session).await;
        self.forget_on_error(&session_id, attached)
    }

    /// Names a Session, or removes its name (`""`).
    pub async fn rename_session(&self, session_id: &str, name: &str) -> Result<(), ReleaseError> {
        let bridge = self.control_bridge(session_id).await?.1;
        Ok(bridge.rename_session(session_id, name).await?)
    }

    /// Terminates a Session. Once it has Ended, deletes its Release if no
    /// other Session uses it.
    pub async fn terminate_session(&self, session_id: &str) -> Result<(), ReleaseError> {
        let (release, bridge) = self.control_bridge(session_id).await?;
        bridge.terminate_session(session_id).await?;
        // Let go of it: an idle bridge of an older Release is closed before
        // the clean-up, or it would keep its Release in use.
        drop(bridge);
        self.state().releases_of.remove(session_id);
        if Some(release) != self.release_for_new_sessions() {
            self.clean_up().await;
        }
        Ok(())
    }

    /// Deletes the Releases older than the one new Sessions use that no
    /// Session uses any more, and returns their IDs. Happens on its own
    /// when the Host is opened or Updated and after a Terminate; call it
    /// when a Session on an older Release has Ended.
    pub async fn remove_unused_releases(&self) -> Result<Vec<String>, ReleaseError> {
        let bridge = self.bridge().await?;
        // This Client's own control channels to older Releases would keep
        // them in use; they start again when needed. Attached Sessions'
        // channels stay (their Sessions keep the Release anyway).
        let mut idle = Vec::new();
        {
            let mut bridges = self.bridges.lock().await;
            let current = &bridge.server().release_id;
            let older: Vec<String> = bridges
                .keys()
                .filter(|id| compare(id, current).is_lt())
                .cloned()
                .collect();
            for id in older {
                match bridges.remove(&id).map(Arc::try_unwrap) {
                    Some(Ok(unused)) => idle.push(unused),
                    Some(Err(shared)) => {
                        bridges.insert(id, shared);
                    }
                    None => {}
                }
            }
        }
        for unused in idle {
            unused.close().await;
        }
        let removed = bridge.remove_unused_releases().await?;
        if !removed.is_empty() {
            let mut bridges = self.bridges.lock().await;
            let mut state = self.state();
            state.installed.retain(|id| !removed.contains(id));
            for id in &removed {
                bridges.remove(id);
            }
        }
        Ok(removed)
    }

    /// Closes every bridge's control channel. Attached Sessions keep their
    /// channels.
    pub async fn close(self) {
        for (_, bridge) in self.bridges.into_inner() {
            if let Ok(bridge) = Arc::try_unwrap(bridge) {
                bridge.close().await;
            }
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update_required(&self) -> ReleaseError {
        match self.decision() {
            UpdateDecision::Required {
                installed,
                update_to,
                oldest_supported,
            } => ReleaseError::UpdateRequired {
                installed,
                oldest_supported,
                update_to,
            },
            // Not reached: only a required Update leaves no Release for
            // new Sessions.
            other => ReleaseError::Bridge(BridgeError::Launch(format!(
                "no Release to use on this Host ({other:?})"
            ))),
        }
    }

    /// Clean-up that runs on its own: a failure changes nothing, and the
    /// next one tries again.
    async fn clean_up(&self) {
        let _ = self.remove_unused_releases().await;
    }

    /// The Release `session_id` runs on, listing the Sessions if it isn't
    /// known.
    async fn release_of(&self, session_id: &str) -> Result<String, ReleaseError> {
        if let Some(release) = self.state().releases_of.get(session_id) {
            return Ok(release.clone());
        }
        self.list_sessions().await?;
        self.state()
            .releases_of
            .get(session_id)
            .cloned()
            .ok_or_else(|| ReleaseError::NoSuchSession {
                session_id: session_id.to_owned(),
            })
    }

    /// The bridge that may attach `session_id`.
    async fn attach_bridge(&self, session_id: &str) -> Result<Arc<Bridge>, ReleaseError> {
        let release = self.release_of(session_id).await?;
        match self.availability(&release) {
            Availability::Attachable => self.bridge_of(&release).await,
            availability => Err(ReleaseError::NotAttachable {
                session_id: session_id.to_owned(),
                availability,
            }),
        }
    }

    /// The bridge to rename or terminate `session_id` through: its own
    /// Release's when this Client supports that Release, else the one new
    /// Sessions use (the request goes on to the Session's worker either
    /// way). Also returns the Session's Release.
    async fn control_bridge(
        &self,
        session_id: &str,
    ) -> Result<(String, Arc<Bridge>), ReleaseError> {
        let release = self.release_of(session_id).await?;
        let bridge = if self.availability(&release).is_attachable() {
            self.bridge_of(&release).await?
        } else {
            self.bridge().await?
        };
        Ok((release, bridge))
    }

    /// Passes `result` on, forgetting the Session's Release on an error:
    /// it may have been Moved, or have Ended.
    fn forget_on_error<T>(
        &self,
        session_id: &str,
        result: Result<T, BridgeError>,
    ) -> Result<T, ReleaseError> {
        if result.is_err() {
            self.state().releases_of.remove(session_id);
        }
        Ok(result?)
    }
}
