//! The worker's listening socket.

use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::net::UnixListener;

use crate::layout::{Layout, ensure_private_dir};
use crate::record::SessionId;

/// A bound socket and the file it is bound to.
pub struct Listener {
    /// The listening socket.
    pub socket: UnixListener,
    /// Its path.
    pub path: PathBuf,
    /// The socket file's device and inode, to tell whether the path still
    /// leads to this socket.
    file: (u64, u64),
}

impl Listener {
    /// Binds at the first usable path the layout offers. Must run inside a
    /// tokio runtime.
    pub fn bind(layout: &Layout, session: &SessionId) -> io::Result<Listener> {
        let mut last_error = io::Error::other("no socket path fits in a socket address");
        for path in layout.socket_paths(session) {
            match bind_at(&path) {
                Ok(listener) => return Ok(listener),
                Err(error) => {
                    eprintln!("cannot listen at {}: {error}", path.display());
                    last_error = error;
                }
            }
        }
        Err(last_error)
    }

    /// Whether the path still leads to this socket. It doesn't if someone
    /// deleted it, for example logind removing `XDG_RUNTIME_DIR` when the
    /// user's last login session ended.
    pub fn is_in_place(&self) -> bool {
        fs::symlink_metadata(&self.path).is_ok_and(|meta| (meta.dev(), meta.ino()) == self.file)
    }

    /// Deletes the socket file if it is still this socket's.
    pub fn remove_file(&self) {
        if self.is_in_place() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn bind_at(path: &Path) -> io::Result<Listener> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("a socket path needs a directory"))?;
    ensure_private_dir(dir)?;
    remove_stale_socket(path)?;
    let socket = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    let meta = fs::symlink_metadata(path)?;
    Ok(Listener {
        socket,
        path: path.to_owned(),
        file: (meta.dev(), meta.ino()),
    })
}

/// Deletes a socket file nobody listens on. Refuses to replace a live one.
fn remove_stale_socket(path: &Path) -> io::Result<()> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !meta.file_type().is_socket() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists and is not a socket", path.display()),
        ));
    }
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            format!("another process listens at {}", path.display()),
        )),
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
