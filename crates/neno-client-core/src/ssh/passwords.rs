//! Passwords remembered in memory for the Client's lifetime.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use crate::Secret;

/// The passwords that logged in, kept in memory only so that reconnecting
/// doesn't ask again. Nothing here is ever written to disk or logged, and
/// each password is wiped from memory when forgotten or dropped.
///
/// Clones share one store. [`SshTarget::new`](super::SshTarget::new) (and
/// so [`SshConfig::resolve`](super::SshConfig::resolve)) gives every target
/// the Client's own store, [`Passwords::client`], which lasts as long as
/// the process; [`Passwords::new`] makes a separate one.
#[derive(Clone, Default)]
pub struct Passwords {
    by_account: Arc<Mutex<HashMap<Account, Secret>>>,
}

/// `user@host:port`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Account {
    user: String,
    host: String,
    port: u16,
}

impl Account {
    fn new(user: &str, host: &str, port: u16) -> Account {
        Account {
            user: user.to_owned(),
            host: host.to_owned(),
            port,
        }
    }
}

impl Passwords {
    /// An empty store of its own.
    pub fn new() -> Passwords {
        Passwords::default()
    }

    /// The Client's store: one per process, kept until it exits.
    pub fn client() -> Passwords {
        static CLIENT: OnceLock<Passwords> = OnceLock::new();
        CLIENT.get_or_init(Passwords::new).clone()
    }

    /// Whether a password is remembered for `user` on `host:port`.
    pub fn contains(&self, user: &str, host: &str, port: u16) -> bool {
        self.lock().contains_key(&Account::new(user, host, port))
    }

    /// Forgets the password for `user` on `host:port`, so that the next
    /// login asks again.
    pub fn forget(&self, user: &str, host: &str, port: u16) {
        self.lock().remove(&Account::new(user, host, port));
    }

    /// Forgets every password.
    pub fn clear(&self) {
        self.lock().clear();
    }

    pub(crate) fn get(&self, user: &str, host: &str, port: u16) -> Option<Secret> {
        self.lock().get(&Account::new(user, host, port)).cloned()
    }

    pub(crate) fn remember(&self, user: &str, host: &str, port: u16, password: Secret) {
        self.lock().insert(Account::new(user, host, port), password);
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Account, Secret>> {
        // A panic elsewhere while holding the lock leaves the map intact.
        self.by_account
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl fmt::Debug for Passwords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Passwords")
            .field("remembered", &self.lock().len())
            .finish()
    }
}
