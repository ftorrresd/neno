//! One neno process per desktop login: `neno --connect <host>`,
//! `neno --new-window` and `neno` alone reach the process already running
//! and ask it to open (or focus) a window, instead of starting a second
//! process that would log in to the same Hosts again.
//!
//! The running process listens on a Unix socket in `$XDG_RUNTIME_DIR/neno/`
//! (private to the user; `/tmp/neno-<uid>/`, created 0700, without it),
//! one per display: `instance-<display>.socket`, where the display is
//! `WAYLAND_DISPLAY`, else `DISPLAY`. Without a display there is no
//! instance to reach (the window couldn't open anyway).
//! `NENO_TEST_INSTANCE_DIR` puts the socket in another folder, for tests.
//!
//! The protocol is one JSON line each way. A later process sends
//! `{"format":1,"open":"<host>"|null,"recipe":"<name>"|null,
//! "activation_token":"…"|null}`, where `open: null` asks for the host
//! picker (unless `recipe` names a Recipe to open), and the instance answers
//! `ok`. Fields are only ever added; unknown ones are ignored. A process
//! that gets no `ok` (the instance is quitting) becomes the instance.
//!
//! [`reach_or_listen`] does all of that: it delivers the request to the
//! running instance, or returns the [`Listener`] that makes this process
//! the instance. A socket left behind by a process that died is replaced.

use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long a request may take to be sent and answered.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The longest request line read.
const MAX_REQUEST: u64 = 64 * 1024;

/// The format of the request line.
const FORMAT: u64 = 1;

/// What a `neno` process asks the running instance for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    /// The Host whose window to open or focus (a name from the config
    /// file, an ssh_config alias or an address); `None`: the host picker.
    pub host: Option<String>,
    /// The Recipe to open (`neno --recipe NAME`), instead of `host`.
    pub recipe: Option<String>,
    /// The desktop's activation token for the user's action that started
    /// the process, so that the window it opens gets focus.
    pub activation_token: Option<String>,
}

impl Opening {
    /// A request from this process's command line, with the activation
    /// token the desktop gave it (`XDG_ACTIVATION_TOKEN` on Wayland,
    /// `DESKTOP_STARTUP_ID` on X11).
    pub fn from_env(host: Option<String>) -> Opening {
        let activation_token = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
        Opening {
            host,
            recipe: None,
            activation_token,
        }
    }

    /// A request for the Recipe `name` (`neno --recipe NAME`).
    pub fn recipe_from_env(name: String) -> Opening {
        Opening {
            recipe: Some(name),
            ..Opening::from_env(None)
        }
    }

    fn to_line(&self) -> String {
        let mut line = serde_json::json!({
            "format": FORMAT,
            "open": self.host,
            "recipe": self.recipe,
            "activation_token": self.activation_token,
        })
        .to_string();
        line.push('\n');
        line
    }

    fn from_line(line: &str) -> Option<Opening> {
        let value: serde_json::Value = serde_json::from_str(line).ok()?;
        let text = |key: &str| match value.get(key) {
            None | Some(serde_json::Value::Null) => Some(None),
            Some(serde_json::Value::String(text)) => Some(Some(text.clone())),
            Some(_) => None,
        };
        Some(Opening {
            host: text("open")?,
            recipe: text("recipe")?,
            activation_token: text("activation_token")?,
        })
    }
}

/// Where this desktop login's instance listens, from the environment:
/// `None` without a display.
pub fn socket_path() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let display = var("WAYLAND_DISPLAY").or_else(|| var("DISPLAY"))?;
    let dir = match var("NENO_TEST_INSTANCE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => match var("XDG_RUNTIME_DIR").map(PathBuf::from) {
            Some(runtime) if runtime.is_absolute() => runtime.join("neno"),
            _ => std::env::temp_dir().join(format!("neno-{}", own_uid()?)),
        },
    };
    Some(dir.join(format!(
        "instance-{}.socket",
        display_key(&display.to_string_lossy())
    )))
}

/// A display name as a file name: `wayland-0`, `_0` for `:0`.
fn display_key(display: &str) -> String {
    let key: String = display
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    // A Wayland display may be a path; keep the socket path short.
    let skip = key.len().saturating_sub(40);
    key[skip..].to_owned()
}

fn own_uid() -> Option<u32> {
    std::fs::metadata("/proc/self").ok().map(|meta| meta.uid())
}

/// What [`reach_or_listen`] did.
#[derive(Debug)]
pub enum Reached {
    /// The running instance took the request: this process is done.
    Delivered,
    /// No instance runs: this process is it, and listens here.
    Listening(Listener),
}

/// Hands `opening` to the instance listening at `path`, or makes this
/// process the instance if there is none (replacing a socket that a dead
/// process left).
pub fn reach_or_listen(path: &Path, opening: &Opening) -> io::Result<Reached> {
    let mut last = None;
    for _ in 0..5 {
        if send(path, opening)? {
            return Ok(Reached::Delivered);
        }
        match Listener::bind(path) {
            Ok(listener) => return Ok(Reached::Listening(listener)),
            Err(error) if error.kind() == ErrorKind::AddrInUse => {
                // Either another process became the instance meanwhile
                // (send to it), or a dead one left its socket.
                if !is_listening(path) {
                    let _ = std::fs::remove_file(path);
                }
                last = Some(error);
            }
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no instance answered")))
}

fn is_listening(path: &Path) -> bool {
    UnixStream::connect(path).is_ok()
}

/// Sends `opening` to the instance at `path`: `false` if none took it
/// (none listens there, or it is quitting).
pub fn send(path: &Path, opening: &Opening) -> io::Result<bool> {
    let mut stream = match UnixStream::connect(path) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    if stream.write_all(opening.to_line().as_bytes()).is_err() {
        return Ok(false);
    }
    let mut answer = String::new();
    let _ = BufReader::new(stream.take(64)).read_line(&mut answer);
    Ok(answer.trim_end() == "ok")
}

/// The running instance's socket. Dropping it stops taking requests and
/// removes the socket, so the next `neno` starts an instance of its own.
#[derive(Debug)]
pub struct Listener {
    listener: Arc<UnixListener>,
    path: PathBuf,
    /// The socket file's identity, so that only ours is removed.
    inode: (u64, u64),
    open: Arc<AtomicBool>,
}

impl Listener {
    /// Listens at `path`, creating its folder (0700) if needed.
    pub fn bind(path: &Path) -> io::Result<Listener> {
        if let Some(dir) = path.parent() {
            private_dir(dir)?;
        }
        let listener = UnixListener::bind(path)?;
        let meta = std::fs::metadata(path)?;
        Ok(Listener {
            listener: Arc::new(listener),
            path: path.to_owned(),
            inode: (meta.dev(), meta.ino()),
            open: Arc::new(AtomicBool::new(true)),
        })
    }

    /// Where it listens.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Takes requests on a thread of its own: each one is answered and
    /// handed to `requested`, until the listener is dropped.
    pub fn serve(&self, requested: impl Fn(Opening) + Send + 'static) -> io::Result<()> {
        let listener = self.listener.clone();
        let open = self.open.clone();
        std::thread::Builder::new()
            .name("neno-instance".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    if !open.load(Ordering::Acquire) {
                        // Dropped: no answer, so the sender starts its own.
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    if let Some(opening) = read_request(&stream) {
                        if !open.load(Ordering::Acquire) {
                            break;
                        }
                        let mut stream = stream;
                        let _ = stream.write_all(b"ok\n");
                        requested(opening);
                    }
                }
            })?;
        Ok(())
    }
}

fn read_request(stream: &UnixStream) -> Option<Opening> {
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    let mut line = String::new();
    BufReader::new(stream.take(MAX_REQUEST))
        .read_line(&mut line)
        .ok()?;
    Opening::from_line(line.trim_end())
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.open.store(false, Ordering::Release);
        let ours =
            std::fs::metadata(&self.path).is_ok_and(|meta| (meta.dev(), meta.ino()) == self.inode);
        if ours {
            // Wake the serving thread out of `accept`, so that it ends.
            let _ = UnixStream::connect(&self.path);
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Creates `dir` private to the user, or checks that it is: a folder of
/// someone else's, or one others can enter, could hold a fake instance.
fn private_dir(dir: &Path) -> io::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
            return Ok(());
        }
        Err(error) => return Err(error),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    let mine = own_uid().is_some_and(|uid| uid == meta.uid());
    if !meta.is_dir() || !mine || meta.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            format!(
                "{} must be a folder only you can use (mode 0700)",
                dir.display()
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_line_reads_back() {
        let opening = Opening {
            host: Some("web".to_owned()),
            recipe: None,
            activation_token: Some("token".to_owned()),
        };
        assert_eq!(
            Opening::from_line(opening.to_line().trim_end()),
            Some(opening)
        );
        let picker = Opening {
            host: None,
            recipe: None,
            activation_token: None,
        };
        assert_eq!(
            Opening::from_line(picker.to_line().trim_end()),
            Some(picker)
        );
    }

    #[test]
    fn a_recipe_request_reads_back() {
        let opening = Opening {
            host: None,
            recipe: Some("work".to_owned()),
            activation_token: None,
        };
        assert_eq!(
            Opening::from_line(opening.to_line().trim_end()),
            Some(opening)
        );
    }

    #[test]
    fn unknown_fields_are_ignored_and_wrong_types_refused() {
        assert_eq!(
            Opening::from_line(r#"{"format":2,"open":"web","later":true}"#),
            Some(Opening {
                host: Some("web".to_owned()),
                recipe: None,
                activation_token: None
            })
        );
        assert_eq!(Opening::from_line(r#"{"open":3}"#), None);
        assert_eq!(Opening::from_line("not json"), None);
    }

    #[test]
    fn displays_become_file_names() {
        assert_eq!(display_key("wayland-0"), "wayland-0");
        assert_eq!(display_key(":0"), "_0");
        assert_eq!(display_key("localhost:10.0"), "localhost_10.0");
        assert_eq!(display_key(&"/x".repeat(40)).len(), 40);
    }
}
