//! Private key files: OpenSSH, PKCS#8, PEM (PKCS#1) and PuTTY (PPK v2 and
//! v3), encrypted or not.

use std::io;
use std::path::{Path, PathBuf};

use russh::keys::{self, PrivateKey, PublicKey};
use zeroize::Zeroizing;

use super::prompter::{PassphraseRequest, Prompter};
use crate::Secret;

/// How many times a wrong passphrase is asked again before giving up.
pub const PASSPHRASE_ATTEMPTS: u32 = 3;

/// Why a private key file couldn't be used.
#[derive(Debug, thiserror::Error)]
pub enum KeyFileError {
    /// The file couldn't be read.
    #[error("cannot read the key file {}: {source}", path.display())]
    Read {
        /// The key file.
        path: PathBuf,
        /// The I/O error.
        #[source]
        source: io::Error,
    },
    /// The file isn't a private key in a format neno reads.
    #[error("{} is not a private key neno can read: {reason}", path.display())]
    Invalid {
        /// The key file.
        path: PathBuf,
        /// What the parser said.
        reason: String,
    },
    /// Every passphrase given was wrong.
    #[error("wrong passphrase for {}", path.display())]
    WrongPassphrase {
        /// The key file.
        path: PathBuf,
    },
    /// The user gave no passphrase.
    #[error("no passphrase was given for {}", path.display())]
    Cancelled {
        /// The key file.
        path: PathBuf,
    },
}

/// Loads a private key, asking `prompter` for its passphrase if it is
/// encrypted. Decoding runs off the async runtime's worker threads.
pub async fn load_private_key(
    path: &Path,
    prompter: &dyn Prompter,
) -> Result<PrivateKey, KeyFileError> {
    let text = std::fs::read_to_string(path).map_err(|source| KeyFileError::Read {
        path: path.to_owned(),
        source,
    })?;
    let text = Zeroizing::new(text);
    let invalid = |error: keys::Error| KeyFileError::Invalid {
        path: path.to_owned(),
        reason: error.to_string(),
    };

    if !looks_encrypted(&text) {
        match decode(text.clone(), None).await {
            Ok(key) => return Ok(key),
            Err(keys::Error::KeyIsEncrypted) => {}
            Err(error) => return Err(invalid(error)),
        }
    }
    for attempt in 1..=PASSPHRASE_ATTEMPTS {
        let request = PassphraseRequest {
            path: path.to_owned(),
            attempt,
        };
        let Some(passphrase) = prompter.key_passphrase(&request).await else {
            return Err(KeyFileError::Cancelled {
                path: path.to_owned(),
            });
        };
        // Each format reports a wrong passphrase differently (a padding,
        // DER or crypto error), so any failure now counts as one.
        if let Ok(key) = decode(text.clone(), Some(passphrase)).await {
            return Ok(key);
        }
    }
    Err(KeyFileError::WrongPassphrase {
        path: path.to_owned(),
    })
}

async fn decode(
    text: Zeroizing<String>,
    passphrase: Option<Secret>,
) -> Result<PrivateKey, keys::Error> {
    let decoded = tokio::task::spawn_blocking(move || {
        keys::decode_secret_key(&text, passphrase.as_ref().map(Secret::expose))
    })
    .await;
    match decoded {
        Ok(result) => result,
        Err(join) => Err(keys::Error::IO(io::Error::other(join))),
    }
}

/// Whether a key file is encrypted, judged from its text. Not every format
/// reports this reliably when decoded without a passphrase (an encrypted
/// PKCS#8 key fails with a DER error), so look first.
fn looks_encrypted(text: &str) -> bool {
    if text.trim_start().starts_with("PuTTY-User-Key-File-") {
        return text.lines().any(|line| {
            line.strip_prefix("Encryption:")
                .is_some_and(|value| value.trim() != "none")
        });
    }
    if text.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----")
        || text.contains("Proc-Type: 4,ENCRYPTED")
    {
        return true;
    }
    if text.contains("-----BEGIN OPENSSH PRIVATE KEY-----") {
        return PrivateKey::from_openssh(text).is_ok_and(|key| key.is_encrypted());
    }
    false
}

/// The public key of a key file, found without its passphrase, as `ssh`
/// does: the file itself if it is a public key, `<file>.pub`, or the
/// public half of an OpenSSH private key (readable even when encrypted) or
/// of an unencrypted one. `None` when none of them gives one.
pub(super) fn public_key_of(path: &Path) -> Option<PublicKey> {
    let public = |text: &str| PublicKey::from_openssh(text.trim()).ok();
    let text = std::fs::read_to_string(path).ok().map(Zeroizing::new);
    if let Some(key) = text.as_deref().and_then(|text| public(text)) {
        return Some(key);
    }
    let mut pub_path = path.as_os_str().to_owned();
    pub_path.push(".pub");
    if let Some(key) = std::fs::read_to_string(&pub_path)
        .ok()
        .and_then(|text| public(&text))
    {
        return Some(key);
    }
    let text = text?;
    if text.contains("-----BEGIN OPENSSH PRIVATE KEY-----") {
        return PrivateKey::from_openssh(text.as_str())
            .ok()
            .map(|key| key.public_key().clone());
    }
    if looks_encrypted(&text) {
        return None;
    }
    keys::decode_secret_key(&text, None)
        .ok()
        .map(|key| key.public_key().clone())
}
