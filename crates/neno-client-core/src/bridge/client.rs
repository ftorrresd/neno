//! Who this Client is, as Sessions' workers see it.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// This Client's identity towards workers: a random ID that fences its
/// input, and the name other Clients show while it holds Control
/// ("Controlled from <name>").
///
/// Input IDs come from here, one counter for every Session and every
/// connection, so they keep growing for as long as the Client runs: a
/// worker drops input whose ID it has seen, so input sent again after a
/// dropped link is never applied twice (and new input is never mistaken
/// for old). Clones share the counter. Use [`ClientIdentity::process`]
/// everywhere in one Client.
#[derive(Clone)]
pub struct ClientIdentity {
    inner: Arc<Inner>,
}

struct Inner {
    id: u64,
    name: String,
    last_input_id: AtomicU64,
}

impl ClientIdentity {
    /// A new identity with a fresh random ID, named `name` (the computer's
    /// name, normally).
    pub fn new(name: impl Into<String>) -> ClientIdentity {
        ClientIdentity {
            inner: Arc::new(Inner {
                id: random_id(),
                name: name.into(),
                last_input_id: AtomicU64::new(0),
            }),
        }
    }

    /// The identity of this process, named after this computer: the same
    /// every time it is asked for.
    pub fn process() -> ClientIdentity {
        static PROCESS: OnceLock<ClientIdentity> = OnceLock::new();
        PROCESS
            .get_or_init(|| ClientIdentity::new(computer_name()))
            .clone()
    }

    /// The Client's ID: random, never 0.
    pub fn id(&self) -> u64 {
        self.inner.id
    }

    /// The name other Clients see while this one holds Control.
    pub fn name(&self) -> &str {
        &self.inner.name
    }

    /// The next input ID.
    pub(crate) fn next_input_id(&self) -> u64 {
        self.inner.last_input_id.fetch_add(1, Ordering::Relaxed) + 1
    }
}

impl fmt::Debug for ClientIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientIdentity")
            .field("id", &self.inner.id)
            .field("name", &self.inner.name)
            .finish()
    }
}

fn random_id() -> u64 {
    let mut bytes = [0u8; 8];
    let id = match rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty()) {
        Ok(8) => u64::from_ne_bytes(bytes),
        // Unlikely; still different per process and per start.
        _ => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            (now.as_nanos() as u64) ^ (u64::from(std::process::id()) << 32)
        }
    };
    id.max(1)
}

/// This computer's host name, or "neno" if it can't be read.
fn computer_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
        .unwrap_or_else(|| "neno".to_owned())
}
