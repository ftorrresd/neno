//! Private key files in OpenSSH, PKCS#8, PEM and PuTTY formats, encrypted
//! or not, with passphrases asked through the `Prompter`.
//!
//! OpenSSH, PKCS#8 and PEM keys are made with `ssh-keygen` at test time.
//! PuTTY keys can't be: `tests/keys/*.ppk` were made with puttygen 0.81,
//! along with their `.pub` files (`puttygen -O public-openssh`). Hardware
//! security keys can't be either without a token: `tests/keys/sk-*` are
//! OpenSSH `sk-ssh-ed25519@openssh.com` and `sk-ecdsa-sha2-nistp256@openssh.com`
//! key files written byte by byte, with a random key handle (the ECDSA one
//! then encrypted with `ssh-keygen -p`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use neno_client_core::Secret;
use neno_client_core::ssh::{
    BoxFuture, KeyFileError, PassphraseRequest, Prompter, PublicKey, load_private_key,
};

const PASSPHRASE: &str = "neno-test-passphrase";

/// Answers passphrase requests from a script and records them.
struct ScriptedPassphrases {
    answers: Mutex<Vec<Option<&'static str>>>,
    requests: Mutex<Vec<PassphraseRequest>>,
}

impl ScriptedPassphrases {
    fn new(answers: &[Option<&'static str>]) -> ScriptedPassphrases {
        ScriptedPassphrases {
            answers: Mutex::new(answers.iter().rev().copied().collect()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<PassphraseRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Prompter for ScriptedPassphrases {
    fn key_passphrase<'a>(
        &'a self,
        request: &'a PassphraseRequest,
    ) -> BoxFuture<'a, Option<Secret>> {
        self.requests.lock().unwrap().push(request.clone());
        let answer = self.answers.lock().unwrap().pop().flatten();
        Box::pin(async move { answer.map(Secret::from) })
    }
}

/// Runs `ssh-keygen` to make a key in `dir` and returns its path.
fn keygen(dir: &Path, name: &str, args: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let status = Command::new("ssh-keygen")
        .args(["-q", "-C", ""])
        .args(args)
        .arg("-f")
        .arg(&path)
        .status()
        .expect("run ssh-keygen");
    assert!(status.success(), "ssh-keygen {args:?} failed");
    path
}

fn public_key_of(private: &Path) -> PublicKey {
    let text = std::fs::read_to_string(private.with_extension("pub"))
        .or_else(|_| std::fs::read_to_string(format!("{}.pub", private.display())))
        .expect("the .pub file");
    PublicKey::from_openssh(text.trim()).expect("a public key")
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/keys")
        .join(name)
}

async fn loads_as_its_public_key(path: &Path, prompter: &ScriptedPassphrases) {
    let key = load_private_key(path, prompter)
        .await
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(
        key.public_key().key_data(),
        public_key_of(path).key_data(),
        "{}",
        path.display()
    );
}

#[tokio::test]
async fn unencrypted_keys_load_without_asking_for_a_passphrase() {
    let dir = tempfile::tempdir().unwrap();
    let keys = [
        keygen(dir.path(), "openssh-ed25519", &["-t", "ed25519", "-N", ""]),
        keygen(
            dir.path(),
            "openssh-rsa",
            &["-t", "rsa", "-b", "2048", "-N", ""],
        ),
        keygen(
            dir.path(),
            "pkcs8-rsa",
            &["-t", "rsa", "-b", "2048", "-m", "PKCS8", "-N", ""],
        ),
        keygen(
            dir.path(),
            "pkcs8-ecdsa",
            &["-t", "ecdsa", "-m", "PKCS8", "-N", ""],
        ),
        keygen(
            dir.path(),
            "pem-rsa",
            &["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", ""],
        ),
        fixture("ppk3-ed25519.ppk"),
    ];
    for key in keys {
        let prompter = ScriptedPassphrases::new(&[]);
        loads_as_its_public_key(&key, &prompter).await;
        assert!(prompter.requests().is_empty(), "{}", key.display());
    }
}

#[tokio::test]
async fn encrypted_keys_load_with_the_passphrase_from_the_prompter() {
    let dir = tempfile::tempdir().unwrap();
    let keys = [
        keygen(
            dir.path(),
            "openssh-ed25519",
            &["-t", "ed25519", "-N", PASSPHRASE],
        ),
        keygen(
            dir.path(),
            "pkcs8-rsa",
            &["-t", "rsa", "-b", "2048", "-m", "PKCS8", "-N", PASSPHRASE],
        ),
        keygen(
            dir.path(),
            "pkcs8-ecdsa",
            &["-t", "ecdsa", "-m", "PKCS8", "-N", PASSPHRASE],
        ),
        keygen(
            dir.path(),
            "pem-rsa",
            &["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", PASSPHRASE],
        ),
        fixture("ppk3-ecdsa-encrypted.ppk"),
        fixture("ppk2-rsa-encrypted.ppk"),
    ];
    for key in keys {
        let prompter = ScriptedPassphrases::new(&[Some(PASSPHRASE)]);
        loads_as_its_public_key(&key, &prompter).await;
        let requests = prompter.requests();
        assert_eq!(requests.len(), 1, "{}", key.display());
        assert_eq!(requests[0].path, key);
        assert_eq!(requests[0].attempt, 1);
    }
}

#[tokio::test]
async fn a_wrong_passphrase_is_asked_again() {
    let dir = tempfile::tempdir().unwrap();
    let keys = [
        keygen(
            dir.path(),
            "openssh-ed25519",
            &["-t", "ed25519", "-N", PASSPHRASE],
        ),
        keygen(
            dir.path(),
            "pkcs8-ecdsa",
            &["-t", "ecdsa", "-m", "PKCS8", "-N", PASSPHRASE],
        ),
        keygen(
            dir.path(),
            "pem-rsa",
            &["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", PASSPHRASE],
        ),
        fixture("ppk3-ecdsa-encrypted.ppk"),
    ];
    for key in keys {
        let prompter = ScriptedPassphrases::new(&[Some("wrong"), Some(PASSPHRASE)]);
        loads_as_its_public_key(&key, &prompter).await;
        let attempts: Vec<u32> = prompter.requests().iter().map(|r| r.attempt).collect();
        assert_eq!(attempts, [1, 2], "{}", key.display());
    }
}

#[tokio::test]
async fn three_wrong_passphrases_give_up() {
    let dir = tempfile::tempdir().unwrap();
    let key = keygen(
        dir.path(),
        "openssh-ed25519",
        &["-t", "ed25519", "-N", PASSPHRASE],
    );
    let prompter = ScriptedPassphrases::new(&[Some("wrong"), Some("still wrong"), Some("nope")]);
    let error = load_private_key(&key, &prompter).await.unwrap_err();
    assert!(
        matches!(error, KeyFileError::WrongPassphrase { .. }),
        "{error:?}"
    );
    assert_eq!(prompter.requests().len(), 3);
}

#[tokio::test]
async fn cancelling_the_passphrase_prompt_skips_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let key = keygen(
        dir.path(),
        "openssh-ed25519",
        &["-t", "ed25519", "-N", PASSPHRASE],
    );
    let prompter = ScriptedPassphrases::new(&[None]);
    let error = load_private_key(&key, &prompter).await.unwrap_err();
    assert!(matches!(error, KeyFileError::Cancelled { .. }), "{error:?}");
}

#[tokio::test]
async fn a_missing_or_unreadable_file_says_which_file() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("id_missing");
    let error = load_private_key(&missing, &ScriptedPassphrases::new(&[]))
        .await
        .unwrap_err();
    assert!(matches!(error, KeyFileError::Read { .. }), "{error:?}");
    assert!(error.to_string().contains("id_missing"), "{error}");

    let public_only = dir.path().join("not-a-key");
    std::fs::write(&public_only, "ssh-ed25519 AAAA\n").unwrap();
    let error = load_private_key(&public_only, &ScriptedPassphrases::new(&[]))
        .await
        .unwrap_err();
    assert!(matches!(error, KeyFileError::Invalid { .. }), "{error:?}");
    assert!(error.to_string().contains("not-a-key"), "{error}");
}

/// A hardware security key's file holds only a handle for the token, so
/// it can't sign without an ssh-agent: loading it says so, before asking
/// for any passphrase.
#[tokio::test]
async fn a_security_key_file_is_not_supported_without_an_agent() {
    for name in ["sk-ed25519", "sk-ecdsa-encrypted"] {
        let path = fixture(name);
        let prompter = ScriptedPassphrases::new(&[Some(PASSPHRASE)]);
        let error = load_private_key(&path, &prompter).await.unwrap_err();
        assert!(
            matches!(error, KeyFileError::SecurityKey { .. }),
            "{name}: {error:?}"
        );
        assert!(prompter.requests().is_empty(), "{name}");
        let message = error.to_string();
        assert!(
            message.contains(name)
                && message.contains("hardware security key")
                && message.contains("not supported without an ssh-agent"),
            "{message}"
        );
    }
}
