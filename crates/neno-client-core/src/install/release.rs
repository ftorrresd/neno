//! The `neno-server` Release a Client installs.

use std::fmt;
use std::sync::{Arc, OnceLock};

use sha2::{Digest, Sha256};

/// The operating system `neno-server` runs on, as `uname -s` names it.
pub const SERVER_OS: &str = "Linux";

/// The architecture `neno-server` is built for, as `uname -m` names it.
pub const SERVER_ARCH: &str = "x86_64";

/// A `neno-server` binary and what it must prove about itself on the Host:
/// its Release ID, its size and its SHA-256.
#[derive(Clone)]
pub struct ServerRelease {
    release_id: String,
    sha256: String,
    binary: Binary,
}

#[derive(Clone)]
enum Binary {
    /// zlib-compressed into the Client, inflated on first use.
    #[cfg_attr(not(neno_embedded_server), allow(dead_code))]
    Embedded {
        zlib: &'static [u8],
        size: u64,
    },
    Shared(Arc<[u8]>),
}

/// The embedded binary, inflated (there is only one per Client).
static INFLATED: OnceLock<Box<[u8]>> = OnceLock::new();

fn inflate(zlib: &'static [u8], size: u64) -> &'static [u8] {
    INFLATED.get_or_init(|| {
        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(zlib, size as usize)
            .expect("build.rs compressed the embedded neno-server")
            .into_boxed_slice()
    })
}

/// A Release ID that can't name a directory on a Host, or a digest that
/// isn't SHA-256.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidRelease {
    /// The Release ID isn't 1-64 characters from `[A-Za-z0-9._+-]`, or
    /// starts with `.`.
    #[error("Release ID {0:?} must be 1-64 characters from [A-Za-z0-9._+-], not starting with '.'")]
    ReleaseId(String),
    /// The digest isn't 64 hexadecimal digits.
    #[error("{0:?} is not a SHA-256 digest")]
    Digest(String),
}

impl ServerRelease {
    /// A Release whose binary must have the SHA-256 `sha256` (hex), as a
    /// release manifest declares it. The binary itself is not hashed here:
    /// the Host checks it after the upload.
    pub fn new(
        release_id: impl Into<String>,
        binary: Vec<u8>,
        sha256: &str,
    ) -> Result<ServerRelease, InvalidRelease> {
        ServerRelease::with(
            release_id.into(),
            Binary::Shared(binary.into()),
            sha256.to_owned(),
        )
    }

    /// A Release whose expected SHA-256 is that of `binary`.
    pub fn from_binary(
        release_id: impl Into<String>,
        binary: Vec<u8>,
    ) -> Result<ServerRelease, InvalidRelease> {
        let sha256 = hex(&Sha256::digest(&binary));
        ServerRelease::with(release_id.into(), Binary::Shared(binary.into()), sha256)
    }

    /// The `neno-server` built into this Client, when it was built with
    /// `NENO_EMBED_SERVER` set to a static `neno-server`. Its Release ID is
    /// the Client's own (`NENO_RELEASE_ID` at build time, like
    /// `neno-server`'s), and its SHA-256 was taken at build time. It is
    /// stored compressed and inflated the first time
    /// [`binary`](Self::binary) is asked for.
    pub fn embedded() -> Option<ServerRelease> {
        #[cfg(neno_embedded_server)]
        {
            static ZLIB: &[u8] = include_bytes!(env!("NENO_EMBEDDED_SERVER_ZLIB"));
            let size = env!("NENO_EMBEDDED_SERVER_SIZE")
                .parse()
                .expect("build.rs wrote a size");
            let release = ServerRelease::with(
                env!("NENO_CLIENT_RELEASE_ID").to_owned(),
                Binary::Embedded { zlib: ZLIB, size },
                env!("NENO_EMBEDDED_SERVER_SHA256").to_owned(),
            );
            return Some(release.expect("build.rs checked the embedded Release"));
        }
        #[allow(unreachable_code)]
        None
    }

    fn with(
        release_id: String,
        binary: Binary,
        sha256: String,
    ) -> Result<ServerRelease, InvalidRelease> {
        if !is_release_id(&release_id) {
            return Err(InvalidRelease::ReleaseId(release_id));
        }
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(InvalidRelease::Digest(sha256));
        }
        Ok(ServerRelease {
            release_id,
            sha256: sha256.to_ascii_lowercase(),
            binary,
        })
    }

    /// The Release ID, which names its directory on the Host.
    pub fn release_id(&self) -> &str {
        &self.release_id
    }

    /// The SHA-256 the binary must report, in lowercase hex.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// The binary's size in bytes.
    pub fn size(&self) -> u64 {
        match &self.binary {
            Binary::Embedded { size, .. } => *size,
            Binary::Shared(bytes) => bytes.len() as u64,
        }
    }

    /// The binary.
    pub fn binary(&self) -> &[u8] {
        match &self.binary {
            Binary::Embedded { zlib, size } => inflate(zlib, *size),
            Binary::Shared(bytes) => bytes,
        }
    }
}

impl fmt::Debug for ServerRelease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerRelease")
            .field("release_id", &self.release_id)
            .field("sha256", &self.sha256)
            .field("size", &self.size())
            .finish()
    }
}

/// Whether `id` can be a Release ID: 1-64 characters from
/// `[A-Za-z0-9._+-]`, not starting with `.` (the rule `neno-server`'s
/// build applies too).
pub fn is_release_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
