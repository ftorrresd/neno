//! Downloads: `GetFile`, then `FileData` while the Client acknowledges,
//! then `GetEnd` with the SHA-256 of the whole file.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

use neno_proto::{
    Body, Envelope, ErrorCode, FileData, GetEnd, GetFile, GetReady, MAX_FILE_DATA, ProtocolError,
    TransferCancelled,
};
use sha2::{Digest, Sha256};

use super::files;
use super::{Flow, Received, Server, io_error, unexpected};

/// Unacknowledged bytes in flight when the Client doesn't say: enough to
/// keep a fast link busy, little enough that keystrokes on the same SSH
/// connection don't wait long behind it.
pub const DEFAULT_WINDOW: u64 = 1024 * 1024;

/// The window's bounds.
const MIN_WINDOW: u64 = MAX_FILE_DATA as u64;
const MAX_WINDOW: u64 = 64 * 1024 * 1024;

/// Runs one download until all of it is sent, it is cancelled, or the
/// Client goes away.
pub(super) fn run(server: &mut Server, request_id: u64, request: &GetFile) -> Flow {
    let (mut file, ready) = match open(server, request_id, request) {
        Ok(opened) => opened,
        Err(error) => {
            server.refuse(error);
            return Flow::Continue;
        }
    };
    let size = ready.size;
    let path = String::from_utf8_lossy(&ready.path).into_owned();
    server.send(&Envelope::request(request_id, Body::GetReady(ready)));
    let window = match request.window {
        0 => DEFAULT_WINDOW,
        window => window.clamp(MIN_WINDOW, MAX_WINDOW),
    };
    let read_error =
        |error: &io::Error| io_error(request_id, &format!("cannot read {path}"), error);
    let mut hasher = Sha256::new();
    if let Err(error) = files::hash_prefix(&file, request.offset, &mut hasher)
        .and_then(|()| file.seek(SeekFrom::Start(request.offset)).map(drop))
    {
        server.refuse(changed_or(request_id, &path, read_error(&error), &error));
        return Flow::Continue;
    }
    let mut sent = request.offset;
    let mut acked = request.offset;
    let mut buf = vec![0u8; MAX_FILE_DATA];
    while sent < size {
        // Take the Client's acknowledgements (and a cancel) as they come,
        // and wait for them while the window is full.
        while sent - acked >= window || server.input_ready() {
            match next_for(server, request_id) {
                Next::Ack(offset) => acked = acked.max(offset.min(sent)),
                Next::Cancel => {
                    server.send(&Envelope::request(
                        request_id,
                        Body::TransferCancelled(TransferCancelled {}),
                    ));
                    return Flow::Continue;
                }
                Next::Other => {}
                Next::Exit => return Flow::Exit,
            }
        }
        let want = (MAX_FILE_DATA as u64)
            .min(size - sent)
            .min(window - (sent - acked)) as usize;
        if let Err(error) = file.read_exact(&mut buf[..want]) {
            server.refuse(changed_or(request_id, &path, read_error(&error), &error));
            return Flow::Continue;
        }
        hasher.update(&buf[..want]);
        server.send(&Envelope::request(
            request_id,
            Body::FileData(FileData {
                offset: sent,
                data: buf[..want].to_vec(),
            }),
        ));
        sent += want as u64;
    }
    server.send(&Envelope::request(
        request_id,
        Body::GetEnd(GetEnd {
            sha256: hasher.finalize().to_vec(),
        }),
    ));
    Flow::Continue
}

/// Opens the file and checks a resume against what it was.
fn open(
    server: &Server,
    request_id: u64,
    request: &GetFile,
) -> Result<(File, GetReady), ProtocolError> {
    let path = files::expand(&request.path, &server.home(request_id)?);
    let shown = path.display().to_string();
    let file = File::open(&path)
        .map_err(|error| io_error(request_id, &format!("cannot open {shown}"), &error))?;
    let meta = file
        .metadata()
        .map_err(|error| io_error(request_id, &format!("cannot read {shown}"), &error))?;
    if !meta.is_file() {
        return Err(ProtocolError::new(
            ErrorCode::NotAFile,
            request_id,
            format!("{shown} is not a file"),
        ));
    }
    let size = meta.len();
    let modified_ns = (meta.mtime().max(0) as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec().max(0) as u64);
    let resuming = request.offset > 0;
    if request.offset > size
        || (resuming && (request.expect_size != size || request.expect_modified_ns != modified_ns))
    {
        return Err(ProtocolError::new(
            ErrorCode::FileChanged,
            request_id,
            format!("{shown} changed since the download started"),
        ));
    }
    Ok((
        file,
        GetReady {
            path: path.as_os_str().as_bytes().to_vec(),
            size,
            modified_ns,
        },
    ))
}

/// A file that ends early has shrunk while it was read.
fn changed_or(
    request_id: u64,
    path: &str,
    other: ProtocolError,
    error: &io::Error,
) -> ProtocolError {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        ProtocolError::new(
            ErrorCode::FileChanged,
            request_id,
            format!("{path} got shorter while it was read"),
        )
    } else {
        other
    }
}

enum Next {
    Ack(u64),
    Cancel,
    Other,
    Exit,
}

/// Reads the next frame during a download and handles anything that isn't
/// about it.
fn next_for(server: &mut Server, request_id: u64) -> Next {
    let envelope = match server.receive() {
        Ok(Some(envelope)) => envelope,
        Ok(None) => return Next::Exit,
        Err(Received::Refused(error)) => {
            server.refuse(error);
            return Next::Other;
        }
        Err(Received::Io(error)) => {
            eprintln!("neno-server transfer: reading the channel failed: {error}");
            return Next::Exit;
        }
    };
    let id = envelope.request_id;
    match envelope.body {
        Some(Body::FileAck(ack)) if id == request_id => Next::Ack(ack.offset),
        Some(Body::CancelTransfer(_)) if id == request_id => Next::Cancel,
        Some(Body::PutFile(_) | Body::GetFile(_)) => {
            server.refuse(unexpected(
                id,
                "a transfer channel runs one Transfer at a time",
            ));
            Next::Other
        }
        Some(body) => {
            server.stray(id, body);
            Next::Other
        }
        None => Next::Other,
    }
}
