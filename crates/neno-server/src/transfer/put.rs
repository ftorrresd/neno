//! Uploads: `PutFile`, then `FileData` from the resume offset, then
//! `PutEnd` with the Client's SHA-256.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use neno_proto::{
    Body, Envelope, ErrorCode, FileAck, ProtocolError, PutDone, PutFile, PutReady,
    TransferCancelled,
};
use rustix::fs::FileType;
use sha2::{Digest, Sha256};

use super::files::{self, IfExists, PlaceError};
use super::{Flow, Received, Server, invalid, io_error, unexpected};
use crate::drops;
use crate::layout::ensure_private_dir;
use crate::record::SessionId;
use crate::storage;

/// An upload in progress.
struct Upload {
    dir: OwnedFd,
    dir_path: PathBuf,
    name: OsString,
    partial: String,
    file: File,
    size: u64,
    position: u64,
    hasher: Sha256,
    if_exists: IfExists,
}

impl Upload {
    fn target(&self) -> PathBuf {
        self.dir_path.join(&self.name)
    }
}

/// Runs one upload until it is done, fails, is cancelled, or the Client
/// goes away (which keeps what arrived, for a resume).
pub(super) fn run(server: &mut Server, request_id: u64, request: &PutFile) -> Flow {
    let mut upload = match prepare(server, request_id, request) {
        Ok(upload) => upload,
        Err(error) => {
            server.refuse(error);
            return Flow::Continue;
        }
    };
    server.send(&Envelope::request(
        request_id,
        Body::PutReady(PutReady {
            offset: upload.position,
            path: upload.target().as_os_str().as_bytes().to_vec(),
        }),
    ));
    loop {
        let envelope = match server.receive() {
            Ok(Some(envelope)) => envelope,
            Ok(None) => return Flow::Exit,
            Err(Received::Refused(error)) => {
                server.refuse(error);
                continue;
            }
            Err(Received::Io(error)) => {
                eprintln!("neno-server transfer: reading the channel failed: {error}");
                return Flow::Exit;
            }
        };
        let id = envelope.request_id;
        let Some(body) = envelope.body else { continue };
        if id != request_id {
            match body {
                Body::PutFile(_) | Body::GetFile(_) => server.refuse(unexpected(
                    id,
                    "a transfer channel runs one Transfer at a time",
                )),
                body => server.stray(id, body),
            }
            continue;
        }
        match body {
            Body::FileData(data) => {
                if let Err(error) = write(&mut upload, request_id, data.offset, &data.data) {
                    server.refuse(error);
                    return Flow::Continue;
                }
                server.send(&Envelope::request(
                    request_id,
                    Body::FileAck(FileAck {
                        offset: upload.position,
                    }),
                ));
            }
            Body::PutEnd(end) => {
                let reply = match finish(upload, request_id, &end.sha256) {
                    Ok(done) => Envelope::request(request_id, Body::PutDone(done)),
                    Err(error) => error.to_envelope(),
                };
                server.send(&reply);
                return Flow::Continue;
            }
            Body::CancelTransfer(_) => {
                files::remove_at(&upload.dir, &upload.partial);
                server.send(&Envelope::request(
                    request_id,
                    Body::TransferCancelled(TransferCancelled {}),
                ));
                return Flow::Continue;
            }
            body => server.stray(id, body),
        }
    }
}

/// Checks the request, finds the destination and opens the partial file.
fn prepare(server: &Server, request_id: u64, request: &PutFile) -> Result<Upload, ProtocolError> {
    files::check_transfer_id(&request.transfer_id).map_err(|e| invalid(request_id, e))?;
    let if_exists = match request.if_exists() {
        neno_proto::IfExists::Refuse => IfExists::Refuse,
        neno_proto::IfExists::Replace => IfExists::Replace,
        neno_proto::IfExists::KeepBoth => IfExists::KeepBoth,
    };
    let is_drop = !request.drop_session_id.is_empty();
    let (dir_path, name) = if is_drop {
        drops_destination(server, request_id, request)?
    } else {
        destination(server, request_id, request)?
    };
    let dir = files::open_dir(&dir_path).map_err(|error| {
        io_error(
            request_id,
            &format!("cannot open {}", dir_path.display()),
            &error,
        )
    })?;
    let target = dir_path.join(&name);
    match files::kind_at(&dir, &name).map_err(|e| {
        io_error(
            request_id,
            &format!("cannot check {}", target.display()),
            &e,
        )
    })? {
        None => {}
        Some(_) if if_exists == IfExists::KeepBoth => {}
        Some(FileType::Directory) => {
            return Err(ProtocolError::new(
                if if_exists == IfExists::Refuse {
                    ErrorCode::FileExists
                } else {
                    ErrorCode::NotAFile
                },
                request_id,
                format!("{} is a directory", target.display()),
            ));
        }
        Some(_) if if_exists == IfExists::Refuse => {
            return Err(ProtocolError::new(
                ErrorCode::FileExists,
                request_id,
                format!("{} already exists", target.display()),
            ));
        }
        Some(_) => {}
    }
    let partial = files::partial_name(&request.transfer_id);
    files::remove_stale_partials(&dir_path, &dir, &partial);
    let shown = dir_path.display().to_string();
    let io = |what: &str| {
        let what = format!("{what} in {shown}");
        move |error: std::io::Error| io_error(request_id, &what, &error)
    };
    // Room is checked before the partial file is created, so a refusal
    // leaves nothing behind.
    let mut position =
        match files::size_at(&dir, &partial).map_err(io("cannot read the partial file"))? {
            Some(len) if !request.restart && len <= request.size => len,
            _ => 0,
        };
    let remaining = request.size - position;
    if is_drop {
        let layout = server.layout(request_id)?;
        let used = storage::used(layout);
        let quota = server.storage_quota;
        if used.saturating_add(remaining) > quota {
            return Err(ProtocolError::new(
                ErrorCode::StorageFull,
                request_id,
                format!(
                    "neno's files on this machine take {} MiB; a Drop of {} MiB would go over \
                     the quota of {} MiB",
                    used.div_ceil(1024 * 1024),
                    remaining.div_ceil(1024 * 1024),
                    quota / (1024 * 1024)
                ),
            ));
        }
    }
    let free = files::free_space(&dir).map_err(io("cannot check the free space"))?;
    if free < remaining {
        return Err(ProtocolError::new(
            ErrorCode::DiskFull,
            request_id,
            format!(
                "{shown} has {} MiB free; the file needs {} MiB",
                free / (1024 * 1024),
                remaining.div_ceil(1024 * 1024)
            ),
        ));
    }
    let file = files::open_partial(&dir, &partial).map_err(io("cannot write"))?;
    let len = file
        .metadata()
        .map_err(io("cannot read the partial file"))?
        .len();
    if len != position {
        file.set_len(0)
            .map_err(io("cannot reset the partial file"))?;
        position = 0;
    }
    let mut hasher = Sha256::new();
    files::hash_prefix(&file, position, &mut hasher).map_err(io("cannot read the partial file"))?;
    let mut upload = Upload {
        dir,
        dir_path,
        name,
        partial,
        file,
        size: request.size,
        position,
        hasher,
        if_exists,
    };
    upload
        .file
        .seek(SeekFrom::Start(position))
        .map_err(io("cannot write the partial file"))?;
    Ok(upload)
}

/// An ordinary destination: a directory to put the file in, or the file's
/// path in an existing directory.
fn destination(
    server: &Server,
    request_id: u64,
    request: &PutFile,
) -> Result<(PathBuf, OsString), ProtocolError> {
    let path = files::expand(&request.path, &server.home(request_id)?);
    if path.is_dir() {
        let name =
            files::check_name(request.name.as_bytes()).map_err(|e| invalid(request_id, e))?;
        return Ok((path, name.to_owned()));
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(invalid(
            request_id,
            format!("{} can't be a file's path", path.display()),
        ));
    };
    if request.path.ends_with(b"/") {
        return Err(ProtocolError::new(
            ErrorCode::NoSuchFile,
            request_id,
            format!("there is no directory {}", path.display()),
        ));
    }
    if !parent.is_dir() {
        return Err(ProtocolError::new(
            ErrorCode::NoSuchFile,
            request_id,
            format!("there is no directory {}", parent.display()),
        ));
    }
    Ok((parent.to_owned(), name.to_owned()))
}

/// A Drop's destination: its Session's Drops folder, created private.
fn drops_destination(
    server: &Server,
    request_id: u64,
    request: &PutFile,
) -> Result<(PathBuf, OsString), ProtocolError> {
    let layout = server.layout(request_id)?;
    let session = SessionId::parse(&request.drop_session_id)
        .map_err(|error| invalid(request_id, error.to_string()))?;
    if !layout.session_dir(&session).is_dir() {
        return Err(ProtocolError::new(
            ErrorCode::NoSuchSession,
            request_id,
            format!("there is no Session {session} on this machine"),
        ));
    }
    let name = files::check_name(request.name.as_bytes()).map_err(|e| invalid(request_id, e))?;
    let dir = if drops::is_top(&request.drop_folder) {
        let dir = layout.drops_dir(&session);
        ensure_private_dir(&dir).map_err(|error| {
            io_error(
                request_id,
                &format!("cannot create {}", dir.display()),
                &error,
            )
        })?;
        dir
    } else {
        let partial = files::partial_name(&request.transfer_id);
        let new = request.drop_folder_new.then_some(partial.as_str());
        drops::folder(layout, &session, &request.drop_folder, new).map_err(|error| {
            invalid(
                request_id,
                format!("cannot make the Drop's folder: {error}"),
            )
        })?
    };
    Ok((dir, name.to_owned()))
}

/// Writes one piece of the file.
fn write(
    upload: &mut Upload,
    request_id: u64,
    offset: u64,
    data: &[u8],
) -> Result<(), ProtocolError> {
    if offset != upload.position {
        return Err(invalid(
            request_id,
            format!(
                "data for offset {offset} arrived where {} was expected",
                upload.position
            ),
        ));
    }
    if upload.position + data.len() as u64 > upload.size {
        return Err(invalid(
            request_id,
            format!("more than the announced {} bytes arrived", upload.size),
        ));
    }
    upload.file.write_all(data).map_err(|error| {
        io_error(
            request_id,
            &format!("cannot write {}", upload.target().display()),
            &error,
        )
    })?;
    upload.hasher.update(data);
    upload.position += data.len() as u64;
    Ok(())
}

/// Checks the digest and puts the file in place.
fn finish(upload: Upload, request_id: u64, sha256: &[u8]) -> Result<PutDone, ProtocolError> {
    let target = upload.target();
    if upload.position != upload.size {
        return Err(invalid(
            request_id,
            format!("only {} of {} bytes arrived", upload.position, upload.size),
        ));
    }
    let digest = upload.hasher.finalize();
    if digest.as_slice() != sha256 {
        files::remove_at(&upload.dir, &upload.partial);
        return Err(ProtocolError::new(
            ErrorCode::DigestMismatch,
            request_id,
            format!(
                "{} arrived damaged (its SHA-256 doesn't match) and was thrown away",
                target.display()
            ),
        ));
    }
    let io = |error: std::io::Error| {
        io_error(
            request_id,
            &format!("cannot save {}", target.display()),
            &error,
        )
    };
    upload.file.sync_all().map_err(io)?;
    let name = files::place(
        &upload.dir,
        &upload.dir_path,
        &upload.partial,
        &upload.name,
        upload.if_exists,
    )
    .map_err(|error| match error {
        PlaceError::Exists(path) => ProtocolError::new(
            ErrorCode::FileExists,
            request_id,
            format!("{} already exists", path.display()),
        ),
        PlaceError::IsDirectory(path) => ProtocolError::new(
            ErrorCode::NotAFile,
            request_id,
            format!("{} is a directory", path.display()),
        ),
        PlaceError::Io(error) => io(error),
    })?;
    Ok(PutDone {
        path: path_bytes(&upload.dir_path.join(name)),
        size: upload.size,
    })
}

fn path_bytes(path: &Path) -> Vec<u8> {
    OsStr::as_bytes(path.as_os_str()).to_vec()
}
