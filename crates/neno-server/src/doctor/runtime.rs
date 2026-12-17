//! `runtime-dir`: where Sessions' sockets go. Workers listen in
//! `$XDG_RUNTIME_DIR/neno`, or in `/tmp/neno-<uid>` when that can't be used
//! (see [`crate::layout`]). Both work; this explains which one is used and
//! why, and finds a fallback directory neno can't use at all.

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{Context, Finding};
use crate::layout::MAX_SOCKET_PATH;

const CHECK: &str = "runtime-dir";

/// The longest socket file name in a socket directory: a Session ID (16
/// hex digits) and `.sock`, after a `/`.
const SOCKET_NAME_LEN: usize = 1 + 16 + 5;

pub(super) fn check(context: &Context) -> Vec<Finding> {
    let fallback = PathBuf::from(format!("/tmp/neno-{}", context.uid));
    let problem = match &context.runtime_dir {
        None => Some(
            Finding::warning(CHECK, "XDG_RUNTIME_DIR isn't set").explained(format!(
                "Logins get a runtime directory from systemd-logind (pam_systemd), and this \
             one has none: containers, `su` and Hosts without systemd are like that. \
             neno-server works without it: Sessions' sockets go in {} instead.",
                fallback.display()
            )),
        ),
        Some(value) => {
            let dir = PathBuf::from(value);
            unusable(&dir, context.uid).map(|why| {
                Finding::warning(CHECK, format!("XDG_RUNTIME_DIR ({}) {why}", dir.display()))
                    .explained(format!(
                        "systemd-logind makes your runtime directory at login and deletes it \
                         when your last login ends. neno-server can't use it now, so \
                         Sessions' sockets go in {} instead.",
                        fallback.display()
                    ))
            })
        }
    };
    let Some(problem) = problem else {
        let dir = PathBuf::from(context.runtime_dir.clone().unwrap_or_default()).join("neno");
        return vec![Finding::ok(
            CHECK,
            format!("Sessions' sockets go in {}", dir.display()),
        )];
    };
    let mut findings = vec![problem];
    if let Some(why) = unusable_fallback(&fallback, context.uid) {
        findings.push(
            Finding::error(CHECK, format!("{} {why}", fallback.display())).explained(format!(
                "With no usable runtime directory, neno-server puts Sessions' sockets in {0}, \
                 and it must be a directory of yours that only you can use. New Sessions \
                 fail until it is: ask whoever made it to delete it, or the Host's \
                 administrator.",
                fallback.display()
            )),
        );
    }
    findings
}

/// Why `XDG_RUNTIME_DIR` can't hold neno's socket directory, if it can't.
fn unusable(dir: &Path, uid: u32) -> Option<String> {
    if !dir.is_absolute() {
        return Some("isn't an absolute path, so it doesn't count".to_owned());
    }
    let meta = match fs::metadata(dir) {
        Ok(meta) => meta,
        Err(_) => return Some("doesn't exist".to_owned()),
    };
    if !meta.is_dir() {
        return Some("isn't a directory".to_owned());
    }
    if meta.uid() != uid {
        return Some("belongs to another user".to_owned());
    }
    let neno = dir.join("neno");
    if let Ok(meta) = fs::symlink_metadata(&neno) {
        if !meta.is_dir() || meta.uid() != uid {
            return Some(format!(
                "holds a {} that isn't a directory of yours",
                neno.display()
            ));
        }
    } else if rustix::fs::access(dir, rustix::fs::Access::WRITE_OK).is_err() {
        return Some("isn't writable".to_owned());
    }
    if neno.as_os_str().as_bytes().len() + SOCKET_NAME_LEN > MAX_SOCKET_PATH {
        return Some("is too long a path for a socket in it".to_owned());
    }
    None
}

/// Why `/tmp/neno-<uid>` can't hold sockets, if it exists and can't. A
/// missing one is fine: workers make it.
fn unusable_fallback(dir: &Path, uid: u32) -> Option<&'static str> {
    let meta = fs::symlink_metadata(dir).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        Some("exists and isn't a directory")
    } else if meta.uid() != uid {
        Some("belongs to another user")
    } else {
        None
    }
}
