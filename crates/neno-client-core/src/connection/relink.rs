//! How a Session attached through a Connection gets a new terminal channel
//! after its channel dropped.
//!
//! The Connection publishes its link ([`Links`]): up, with the [`Route`]
//! that opens channels on it (through the bridge that attaching the
//! Session would take, see [`crate::releases`]: its own Release's, or after
//! a Move or for an Interrupted Session the newer one's), down while it
//! reconnects, or closed for good.
//! A Session that lost its channel asks its [`Relink`] for a new one: a
//! task waits until the link is up, opens a channel on it, and hands it to
//! the Session, which then attaches over it as a resumed attach (see
//! `neno_proto`'s "Control"). Nothing the Session had queued to send goes
//! over the new channel: the old channel's queue went with it.
//!
//! Attaches that fail before the replica caught up wait longer each time
//! ([`Backoff`]), so a Session its worker keeps refusing doesn't spin.
//! Failing does not go on for ever: a channel that can't be opened for a
//! reason that won't change, [`GIVE_UP_AFTER`] failed launches in a row on
//! one link, or as many failed attaches in a row on one link close the
//! Session for good with the reason (a new link starts the count again,
//! since a dropped link explains failures on the old one).

use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};

use super::{Backoff, ReconnectPolicy};
use crate::bridge::{ActivityHandler, BridgeError, Channel, Launcher, open_channel};
use crate::releases::HostSessions;

/// The Connection's link, as Sessions see it.
#[derive(Clone, Debug)]
pub(crate) enum Links {
    /// Connected: terminal channels open as `route` says. Each link the
    /// Connection brings up has an `epoch` of its own.
    Up { epoch: u64, route: Route },
    /// Not connected now; it may be again.
    Down,
    /// Closed for good, for this reason.
    Closed(String),
}

/// Where a Session's terminal channels open.
#[derive(Clone, Debug)]
pub(crate) enum Route {
    /// Through this launcher, whatever the Session's Release.
    Launcher(Launcher),
    /// Through the bridge of the Session's Release on the Host.
    Releases(Arc<HostSessions>),
}

impl Route {
    /// The launcher for `session`, which last ran on `release` (`None`:
    /// not known yet).
    async fn launcher(&self, session: &str, release: Option<&str>) -> Result<Launcher, String> {
        let bridge = match self {
            Route::Launcher(launcher) => return Ok(launcher.clone()),
            Route::Releases(sessions) => sessions.relink_bridge(session, release).await,
        };
        bridge
            .map(|bridge| bridge.launcher().clone())
            .map_err(|error| error.to_string())
    }
}

/// How many launches, or attaches, in a row may fail on one link before a
/// Session stops attaching again by itself.
pub(crate) const GIVE_UP_AFTER: u32 = 8;

/// What a Session waiting for a new channel gets.
pub(crate) enum Found {
    /// A fresh channel, on the Connection's link `epoch`.
    Channel { channel: Channel, epoch: u64 },
    /// The Connection was closed for good.
    Closed(String),
    /// No channel can be opened for the Session, for this reason, though
    /// the link is up: trying again won't help.
    Failed(String),
}

/// A Session's way back after its channel dropped. See the module docs.
pub(crate) struct Relink {
    links: watch::Receiver<Links>,
    runtime: Handle,
    policy: ReconnectPolicy,
    storage_quota: u64,
    /// The channel being looked for.
    pending: Option<oneshot::Receiver<Found>>,
    /// Attaches in a row that failed before catching up.
    failures: u32,
    /// Off once the Session detached, Ended or closed for good.
    active: bool,
    /// The link the Session's channel runs on.
    epoch: Option<u64>,
}

impl Relink {
    /// A way back through the Connection whose link `links` publishes.
    /// Needs a tokio runtime, whose tasks will look for channels.
    pub(crate) fn new(
        links: watch::Receiver<Links>,
        policy: ReconnectPolicy,
        storage_quota: u64,
    ) -> Relink {
        Relink {
            links,
            runtime: Handle::current(),
            policy,
            storage_quota,
            pending: None,
            failures: 0,
            active: true,
            epoch: None,
        }
    }

    /// Whether the Session still attaches again by itself.
    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    /// Whether a channel is being looked for.
    pub(crate) fn is_waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// Stops attaching again by itself.
    pub(crate) fn stop(&mut self) {
        self.active = false;
        self.pending = None;
    }

    /// The caller attached the Session itself: start afresh.
    pub(crate) fn restart(&mut self) {
        self.active = true;
        self.pending = None;
        self.failures = 0;
        self.epoch = self.current_epoch();
    }

    /// The Session's channel runs on the link `epoch` now. Failures on an
    /// earlier link don't count against this one.
    pub(crate) fn on_link(&mut self, epoch: u64) {
        if self.epoch != Some(epoch) {
            self.failures = 0;
        }
        self.epoch = Some(epoch);
    }

    /// Whether the link the Session's channel runs on is known to be gone,
    /// even if the channel hasn't said so yet.
    pub(crate) fn link_is_gone(&self) -> bool {
        self.active && self.current_epoch() != self.epoch
    }

    fn current_epoch(&self) -> Option<u64> {
        match &*self.links.borrow() {
            Links::Up { epoch, .. } => Some(*epoch),
            _ => None,
        }
    }

    /// An attach failed before the replica caught up.
    pub(crate) fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
    }

    /// Attaches in a row that failed before catching up.
    pub(crate) fn failures(&self) -> u32 {
        self.failures
    }

    /// Whether attaches failed so often in a row on this link that trying
    /// again won't help.
    pub(crate) fn should_give_up(&self) -> bool {
        self.failures >= GIVE_UP_AFTER
    }

    /// An attach caught up.
    pub(crate) fn succeeded(&mut self) {
        self.failures = 0;
    }

    /// Why the Connection was closed for good, if it was.
    pub(crate) fn closed_reason(&self) -> Option<String> {
        match &*self.links.borrow() {
            Links::Closed(reason) => Some(reason.clone()),
            _ => None,
        }
    }

    /// Waits until the Connection is closed for good, and says why.
    pub(crate) async fn closed(&mut self) -> String {
        match self
            .links
            .wait_for(|links| matches!(links, Links::Closed(_)))
            .await
        {
            Ok(links) => match &*links {
                Links::Closed(reason) => reason.clone(),
                _ => unreachable!(),
            },
            Err(_) => GONE.to_owned(),
        }
    }

    /// Starts looking for a new channel; `on_activity` is called once one
    /// is found (or the Connection closed).
    pub(crate) fn request(
        &mut self,
        on_activity: Option<ActivityHandler>,
        session: String,
        release: Option<String>,
    ) {
        let delay = if self.failures == 0 {
            Duration::ZERO
        } else {
            let mut backoff = Backoff::new(&self.policy);
            (0..self.failures)
                .map(|_| backoff.next_delay())
                .last()
                .unwrap_or_default()
        };
        let (found, pending) = oneshot::channel();
        self.pending = Some(pending);
        let links = self.links.clone();
        let policy = self.policy.clone();
        let quota = self.storage_quota;
        self.runtime.spawn(async move {
            let looking = Looking {
                delay,
                policy,
                storage_quota: quota,
                on_activity: on_activity.clone(),
                session,
                release,
            };
            let result = find(links, looking).await;
            if found.send(result).is_ok()
                && let Some(on_activity) = on_activity
            {
                on_activity();
            }
        });
    }

    /// What was found, if it has been.
    pub(crate) fn try_found(&mut self) -> Option<Found> {
        let pending = self.pending.as_mut()?;
        let found = match pending.try_recv() {
            Ok(found) => found,
            Err(oneshot::error::TryRecvError::Empty) => return None,
            Err(oneshot::error::TryRecvError::Closed) => Found::Closed(GONE.to_owned()),
        };
        self.pending = None;
        Some(found)
    }

    /// Waits for what is being looked for; `None` if nothing is.
    pub(crate) async fn found(&mut self) -> Option<Found> {
        let pending = self.pending.as_mut()?;
        let found = pending
            .await
            .unwrap_or_else(|_| Found::Closed(GONE.to_owned()));
        self.pending = None;
        Some(found)
    }
}

const GONE: &str = "the Connection is gone";

/// Waits `delay`, then until the link is up, and opens a channel on it.
/// Opening fails while a dropping link isn't noticed yet: then it waits for
/// the link to change, or tries again after a while.
/// What a task looking for a channel needs.
struct Looking {
    /// How long to wait first.
    delay: Duration,
    policy: ReconnectPolicy,
    storage_quota: u64,
    on_activity: Option<ActivityHandler>,
    /// The Session.
    session: String,
    /// The Release the Session last ran on.
    release: Option<String>,
}

async fn find(mut links: watch::Receiver<Links>, looking: Looking) -> Found {
    let Looking {
        delay,
        policy,
        storage_quota,
        on_activity,
        session,
        release,
    } = looking;
    tokio::time::sleep(delay).await;
    let mut backoff = Backoff::new(&policy);
    // Launches that failed in a row on the link `failing.0`.
    let mut failing: (u64, u32) = (0, 0);
    loop {
        let links_now = links.borrow_and_update().clone();
        match links_now {
            Links::Closed(reason) => return Found::Closed(reason),
            Links::Up { epoch, route } => {
                let launched = match route.launcher(&session, release.as_deref()).await {
                    Ok(launcher) => launcher.launch(storage_quota, on_activity.clone()).await,
                    Err(error) => Err(BridgeError::Launch(error)),
                };
                match launched {
                    Ok(link) => {
                        return Found::Channel {
                            channel: open_channel(link),
                            epoch,
                        };
                    }
                    Err(error) => {
                        if failing.0 != epoch {
                            failing = (epoch, 0);
                            backoff = Backoff::new(&policy);
                        }
                        failing.1 += 1;
                        if is_permanent(&error) || failing.1 >= GIVE_UP_AFTER {
                            return Found::Failed(format!(
                                "cannot attach the Session again: {error}"
                            ));
                        }
                        tokio::select! {
                            changed = links.changed() => if changed.is_err() {
                                return Found::Closed(GONE.to_owned());
                            },
                            () = tokio::time::sleep(backoff.next_delay()) => {}
                        }
                        continue;
                    }
                }
            }
            Links::Down => {}
        }
        if links.changed().await.is_err() {
            return Found::Closed(GONE.to_owned());
        }
    }
}

/// Whether a failed launch will fail the same way however often it is
/// tried on this link.
fn is_permanent(error: &BridgeError) -> bool {
    !matches!(
        error,
        BridgeError::Launch(_)
            | BridgeError::Closed { .. }
            | BridgeError::Timeout { .. }
            | BridgeError::NotConnected { .. }
    )
}
