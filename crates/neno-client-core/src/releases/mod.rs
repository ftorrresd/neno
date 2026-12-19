//! Releases side by side on a Host (ADR 0009): which `neno-server` Release
//! this Client uses there, when to offer an Update, and which bridge serves
//! each Session.
//!
//! A Host may have several `neno-server` Releases installed, and each
//! Session runs on, and is served by, the Release that started it. This
//! Client is one Release too ([`ClientRelease`]): it carries its own
//! `neno-server`, and it declares the oldest `neno-server` Release it
//! supports. What it does on a Host depends on the newest Release there
//! ([`ClientRelease::plan`]):
//!
//! - **none, its own, or a newer one:** it installs its own Release if it
//!   is missing, and new Sessions use it. Sessions on newer Releases are
//!   listed as needing a newer neno ([`Availability::NeedsNewerClient`]).
//! - **an older one it supports:** it offers an Update
//!   ([`UpdateDecision::Ask`]), asked once per Host per Client release unless
//!   the user said not to ask again for that Host ([`UpdateAnswers`]). Until
//!   the user accepts, nothing changes on the Host and new Sessions use the
//!   newest Release there. Updating installs this Client's Release beside
//!   the old one: running Sessions stay on theirs, new ones use the new one.
//! - **an older one it doesn't support** (below its floor): the Host must
//!   be Updated before it can be used ([`UpdateDecision::Required`]). After
//!   that, the older Sessions are listed but can't be attached
//!   ([`Availability::BelowFloor`]).
//!
//! The Local Host (ADR 0019) is never asked: new Sessions there use this
//! Client's Release at once, installed if it is missing
//! ([`ClientRelease::plan_without_asking`], [`HostSessions::open_local`]),
//! and running Sessions stay on theirs.
//!
//! [`HostSessions`] does all this over a Host's one
//! [`crate::channel::HostChannels`]: it routes
//! every Session to the bridge of its own Release (so one Host can have
//! bridges of several Releases running), Updates on request, and deletes
//! Releases no Session uses any more. Sessions come onto a newer Release
//! in two ways: an Interrupted Session is attached through the bridge of
//! the Release new Sessions use, which Recovers it onto that Release (its
//! programs are gone anyway), and a running one is Moved there when the
//! user asks and confirms that its programs end ([`MoveOffer`]). Either way
//! the old Release's own binary exports the saved screen for the new one.
//! Within the supported range the bridge
//! protocol only adds things, and features are turned on from the
//! capabilities each bridge announces ([`crate::bridge::ServerInfo::has`]).

mod answers;
mod host;

use std::fmt;

use neno_proto::release::{compare, newest};

pub use answers::{AnswersError, HostAnswer, UpdateAnswers};
pub use host::{ConfirmedMove, HostSessions, HostSessionsOptions, MoveOffer, ReleaseError};

use crate::install::{ServerRelease, is_release_id};

/// The oldest `neno-server` Release this Client release supports: every
/// build of 0.0.1, development builds included. Raise it only with a
/// breaking protocol change; Hosts below it must then be Updated.
pub const OLDEST_SUPPORTED_SERVER: &str = "0.0.1-0";

/// This Client's Release: the `neno-server` it carries, and the oldest
/// `neno-server` Release it supports.
#[derive(Clone, Debug)]
pub struct ClientRelease {
    server: ServerRelease,
    oldest_supported: String,
}

/// A floor that can't be this Client's.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidClientRelease {
    /// The floor isn't a Release ID.
    #[error("{0:?} is not a Release ID")]
    Floor(String),
    /// The floor is newer than the Client's own Release.
    #[error("a Client of Release {own} can't require neno-server {oldest_supported} or newer")]
    FloorAboveOwn {
        /// The Client's Release.
        own: String,
        /// The floor.
        oldest_supported: String,
    },
}

impl ClientRelease {
    /// A Client whose own Release is `server`'s and which supports every
    /// `neno-server` from `oldest_supported` on.
    pub fn new(
        server: ServerRelease,
        oldest_supported: &str,
    ) -> Result<ClientRelease, InvalidClientRelease> {
        if !is_release_id(oldest_supported) {
            return Err(InvalidClientRelease::Floor(oldest_supported.to_owned()));
        }
        if compare(oldest_supported, server.release_id()).is_gt() {
            return Err(InvalidClientRelease::FloorAboveOwn {
                own: server.release_id().to_owned(),
                oldest_supported: oldest_supported.to_owned(),
            });
        }
        Ok(ClientRelease {
            server,
            oldest_supported: oldest_supported.to_owned(),
        })
    }

    /// This Client: the `neno-server` embedded in it and
    /// [`OLDEST_SUPPORTED_SERVER`]. `None` if it was built without one.
    pub fn current() -> Option<ClientRelease> {
        ClientRelease::new(ServerRelease::embedded()?, OLDEST_SUPPORTED_SERVER).ok()
    }

    /// The Client's Release ID.
    pub fn release_id(&self) -> &str {
        self.server.release_id()
    }

    /// The `neno-server` of the Client's Release.
    pub fn server(&self) -> &ServerRelease {
        &self.server
    }

    /// The oldest `neno-server` Release it supports.
    pub fn oldest_supported(&self) -> &str {
        &self.oldest_supported
    }

    /// Whether this Client can attach a Session running on `release`.
    pub fn availability(&self, release: &str) -> Availability {
        if compare(release, self.release_id()).is_gt() {
            Availability::NeedsNewerClient {
                release: release.to_owned(),
            }
        } else if compare(release, &self.oldest_supported).is_lt() {
            Availability::BelowFloor {
                release: release.to_owned(),
                oldest_supported: self.oldest_supported.clone(),
            }
        } else {
            Availability::Attachable
        }
    }

    /// What connecting to a Host that is never asked about Updates (the
    /// Local Host, ADR 0019) does, whatever is installed there: install
    /// this Client's Release if it is missing, and start new Sessions on
    /// it.
    pub fn plan_without_asking(&self) -> Plan {
        Plan {
            decision: UpdateDecision::UpToDate,
            install_own: true,
            release_for_new_sessions: Some(self.release_id().to_owned()),
        }
    }

    /// What connecting to a Host with the Releases `installed` does, given
    /// the user's earlier `answer` about Updating that Host. See the
    /// [module docs](self).
    pub fn plan(&self, installed: &[String], answer: Option<&HostAnswer>) -> Plan {
        let own = self.release_id();
        let up_to_date = self.plan_without_asking();
        let Some(newest) = newest(installed.iter().map(String::as_str)) else {
            return up_to_date;
        };
        if compare(newest, own).is_ge() || installed.iter().any(|id| id == own) {
            return up_to_date;
        }
        let installed = newest.to_owned();
        let update_to = own.to_owned();
        if !self.availability(newest).is_attachable() {
            return Plan {
                decision: UpdateDecision::Required {
                    installed,
                    update_to,
                    oldest_supported: self.oldest_supported.clone(),
                },
                install_own: false,
                release_for_new_sessions: None,
            };
        }
        let decision = match answer {
            Some(answer) if answer.never_ask || answer.declined.as_deref() == Some(own) => {
                UpdateDecision::Declined {
                    installed: installed.clone(),
                    update_to,
                    never_ask: answer.never_ask,
                }
            }
            _ => UpdateDecision::Ask {
                installed: installed.clone(),
                update_to,
            },
        };
        Plan {
            decision,
            install_own: false,
            release_for_new_sessions: Some(installed),
        }
    }
}

/// What connecting to a Host does about its Releases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Whether to offer, or require, an Update.
    pub decision: UpdateDecision,
    /// Whether to install the Client's own Release now (when it is missing,
    /// with nothing to ask), or just check it.
    pub install_own: bool,
    /// The Release new Sessions use; `None` until the Host is Updated.
    pub release_for_new_sessions: Option<String>,
}

/// Whether the user has a decision to make about Updating a Host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateDecision {
    /// Nothing to decide: the Host has this Client's Release, or a newer
    /// one, or it is being installed for the first time.
    UpToDate,
    /// Ask whether to Update: the newest Release there is older than the
    /// Client's. Until the answer, new Sessions use `installed`.
    Ask {
        /// The newest Release on the Host.
        installed: String,
        /// The Client's Release.
        update_to: String,
    },
    /// Don't ask: the user declined this Update (for this Client release,
    /// or for good with "don't ask again for this Host"). Everything stays
    /// on `installed`; an Update can still be requested.
    Declined {
        /// The newest Release on the Host.
        installed: String,
        /// The Client's Release.
        update_to: String,
        /// Whether the user said not to ask again for this Host.
        never_ask: bool,
    },
    /// The Host must be Updated before it can be used: its newest Release
    /// is older than the Client supports.
    Required {
        /// The newest Release on the Host.
        installed: String,
        /// The Client's Release.
        update_to: String,
        /// The oldest Release the Client supports.
        oldest_supported: String,
    },
}

/// Whether this Client can attach a Session, given the Release it runs on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    /// It can, through that Release's bridge.
    Attachable,
    /// The Session runs on a newer Release than this Client's: it needs a
    /// newer neno.
    NeedsNewerClient {
        /// The Session's Release.
        release: String,
    },
    /// The Session runs on a Release older than this Client supports. It
    /// keeps running; attach it with an older neno, or Move it.
    BelowFloor {
        /// The Session's Release.
        release: String,
        /// The oldest Release the Client supports.
        oldest_supported: String,
    },
}

impl Availability {
    /// Whether the Session can be attached.
    pub fn is_attachable(&self) -> bool {
        *self == Availability::Attachable
    }
}

/// The label for a Session in lists.
impl fmt::Display for Availability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Availability::Attachable => f.write_str("attachable"),
            Availability::NeedsNewerClient { release } => {
                write!(f, "needs neno {release} or newer")
            }
            Availability::BelowFloor {
                release,
                oldest_supported,
            } => write!(
                f,
                "runs on neno-server {release}, older than this neno supports \
                 ({oldest_supported} or newer)"
            ),
        }
    }
}
