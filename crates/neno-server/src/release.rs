//! The Release identity: what `neno-server version` prints, and what a
//! Client learns about the Release that serves a Session.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

/// Identifies one `neno-server` Release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseIdentity {
    /// The crate version, such as `0.1.0`.
    pub version: &'static str,
    /// The immutable ID shared by a Release's Client and server, set at
    /// build time; `<version>-dev` for unreleased builds.
    pub release_id: &'static str,
    /// The bridge protocol revision.
    pub protocol_revision: u32,
    /// The libghostty-vt snapshot format. A Client may send or receive
    /// snapshots only when its format is equal; otherwise it syncs through
    /// plain terminal output.
    pub snapshot_format: &'static str,
    /// The Rust target triple the binary was built for.
    pub target: &'static str,
}

impl ReleaseIdentity {
    /// The identity of this binary.
    pub fn current() -> ReleaseIdentity {
        ReleaseIdentity {
            version: env!("CARGO_PKG_VERSION"),
            release_id: env!("NENO_RELEASE_ID"),
            protocol_revision: neno_proto::PROTOCOL_REVISION,
            snapshot_format: neno_vt::snapshot_format(),
            target: env!("NENO_TARGET"),
        }
    }
}

/// One `key: value` line per field, in a fixed order.
impl fmt::Display for ReleaseIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "version: {}", self.version)?;
        writeln!(f, "release-id: {}", self.release_id)?;
        writeln!(f, "protocol-revision: {}", self.protocol_revision)?;
        writeln!(f, "snapshot-format: {}", self.snapshot_format)?;
        writeln!(f, "target: {}", self.target)
    }
}

/// The SHA-256 of this process's own executable, in lowercase hex.
///
/// It reads `/proc/self/exe`, which is the file that was executed even if
/// it has been renamed since, so an installer can run a freshly uploaded
/// binary once and learn whether the bytes on disk are the ones it sent.
pub fn own_sha256() -> io::Result<String> {
    let mut file = File::open("/proc/self/exe")?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            n => hasher.update(&buffer[..n]),
        }
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Overrides [`build_sha256`], for tests that need a worker of another
/// build with the same Release ID.
pub const BUILD_OVERRIDE: &str = "NENO_TEST_BUILD_SHA256";

/// This build's identity: the SHA-256 of the executable this process
/// started from ([`own_sha256`]), worked out once. Two builds may carry the
/// same Release ID (a developer rebuild, or another Client's upload of a
/// different binary under that ID); a bridge pipes only to a worker whose
/// build is its own. Empty if the executable can't be read.
pub fn build_sha256() -> &'static str {
    static BUILD: OnceLock<String> = OnceLock::new();
    BUILD.get_or_init(|| {
        std::env::var(BUILD_OVERRIDE)
            .ok()
            .filter(|digest| !digest.is_empty())
            .unwrap_or_else(|| own_sha256().unwrap_or_default())
    })
}
