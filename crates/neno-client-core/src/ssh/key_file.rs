//! Private key files: OpenSSH, PKCS#8, PEM (PKCS#1) and PuTTY (PPK v2 and
//! v3), encrypted or not; and OpenSSH certificate files.

use std::io;
use std::path::{Path, PathBuf};

use russh::keys::{self, Algorithm, Certificate, PrivateKey, PublicKey};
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
    /// The file is a hardware security key (FIDO), which only an
    /// ssh-agent can sign with.
    #[error(
        "{} is a hardware security key ({algorithm}), which is not supported without an \
         ssh-agent: add it to your agent with ssh-add",
        path.display()
    )]
    SecurityKey {
        /// The key file.
        path: PathBuf,
        /// Its algorithm, such as `sk-ssh-ed25519@openssh.com`.
        algorithm: String,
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

    if let Some(algorithm) = security_key_algorithm(&text) {
        return Err(KeyFileError::SecurityKey {
            path: path.to_owned(),
            algorithm,
        });
    }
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

/// The algorithm of a hardware security key file (`sk-…@openssh.com`),
/// read from its public half, which isn't encrypted. Only OpenSSH's format
/// holds such keys.
fn security_key_algorithm(text: &str) -> Option<String> {
    if !text.contains("-----BEGIN OPENSSH PRIVATE KEY-----") {
        return None;
    }
    let algorithm = PrivateKey::from_openssh(text).ok()?.algorithm();
    matches!(
        algorithm,
        Algorithm::SkEd25519 | Algorithm::SkEcdsaSha2NistP256
    )
    .then(|| algorithm.to_string())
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

/// Why an OpenSSH certificate file couldn't be used.
#[derive(Debug, thiserror::Error)]
pub enum CertificateError {
    /// The file couldn't be read.
    #[error("cannot read the certificate {}: {source}", path.display())]
    Read {
        /// The certificate file.
        path: PathBuf,
        /// The I/O error.
        #[source]
        source: io::Error,
    },
    /// The file isn't an OpenSSH certificate.
    #[error("{} is not an OpenSSH certificate: {reason}", path.display())]
    Invalid {
        /// The certificate file.
        path: PathBuf,
        /// What the parser said.
        reason: String,
    },
    /// The certificate is for another key than the one it was paired with.
    #[error("{} certifies a different key than {}", path.display(), key.display())]
    OtherKey {
        /// The certificate file.
        path: PathBuf,
        /// The private key file.
        key: PathBuf,
    },
}

/// Reads an OpenSSH certificate (`id_ed25519-cert.pub`).
pub(super) fn load_certificate(path: &Path) -> Result<Certificate, CertificateError> {
    let text = std::fs::read_to_string(path).map_err(|source| CertificateError::Read {
        path: path.to_owned(),
        source,
    })?;
    Certificate::from_openssh(text.trim()).map_err(|error| CertificateError::Invalid {
        path: path.to_owned(),
        reason: error.to_string(),
    })
}

/// Where OpenSSH looks for the certificate of a key file: `<key>-cert.pub`.
pub(super) fn certificate_next_to(key: &Path) -> PathBuf {
    let mut name = key.as_os_str().to_owned();
    name.push("-cert.pub");
    PathBuf::from(name)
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
