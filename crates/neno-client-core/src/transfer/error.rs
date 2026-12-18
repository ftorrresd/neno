//! Why a Transfer failed.

use std::fmt;

use neno_proto::ErrorCode;

/// What kind of failure a [`TransferError`] is, for deciding what to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TransferErrorKind {
    /// The destination exists. Ask the user, then
    /// [`super::Transfers::retry`] with [`super::IfExists::Replace`] or
    /// [`super::IfExists::KeepBoth`]; what was copied is kept, so the retry
    /// doesn't copy it again.
    Exists,
    /// The copy didn't match the original's SHA-256 (even after starting
    /// again from the beginning) and was thrown away.
    DigestMismatch,
    /// A Drop would take neno's files on the Host over the total storage
    /// quota.
    StorageFull,
    /// The destination's disk (or the user's disk quota there) is full.
    DiskFull,
    /// The file, or the directory it should go into, doesn't exist.
    NotFound,
    /// The path names something other than a regular file.
    NotAFile,
    /// The account isn't allowed to read or write there.
    PermissionDenied,
    /// The source changed while it was being copied.
    Changed,
    /// Reading or writing a file on this computer failed.
    Local,
    /// `neno-server` refused for another reason.
    Refused,
    /// The Host's `neno-server` can't transfer files: Update it.
    Unsupported,
}

/// Why a Transfer failed: a kind to act on and a message to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferError {
    kind: TransferErrorKind,
    message: String,
}

impl TransferError {
    pub(super) fn new(kind: TransferErrorKind, message: impl Into<String>) -> TransferError {
        TransferError {
            kind,
            message: message.into(),
        }
    }

    /// What kind of failure it is.
    pub fn kind(&self) -> TransferErrorKind {
        self.kind
    }

    /// What happened, for the user.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// A refusal from `neno-server`.
    pub(super) fn refused(error: &neno_proto::Error) -> TransferError {
        let kind = match error.code() {
            ErrorCode::FileExists => TransferErrorKind::Exists,
            ErrorCode::DigestMismatch => TransferErrorKind::DigestMismatch,
            ErrorCode::StorageFull => TransferErrorKind::StorageFull,
            ErrorCode::DiskFull => TransferErrorKind::DiskFull,
            ErrorCode::NoSuchFile | ErrorCode::NoSuchSession => TransferErrorKind::NotFound,
            ErrorCode::NotAFile => TransferErrorKind::NotAFile,
            ErrorCode::PermissionDenied => TransferErrorKind::PermissionDenied,
            ErrorCode::FileChanged => TransferErrorKind::Changed,
            _ => TransferErrorKind::Refused,
        };
        TransferError::new(kind, error.message.clone())
    }

    /// A failed file operation on this computer.
    pub(super) fn local(what: impl fmt::Display, error: &std::io::Error) -> TransferError {
        use rustix::io::Errno;
        let errno = error.raw_os_error().map(Errno::from_raw_os_error);
        let kind = match (errno, error.kind()) {
            (Some(Errno::NOSPC | Errno::DQUOT), _) => TransferErrorKind::DiskFull,
            (Some(Errno::ISDIR), _) => TransferErrorKind::NotAFile,
            (Some(Errno::NOTDIR), _) | (_, std::io::ErrorKind::NotFound) => {
                TransferErrorKind::NotFound
            }
            (_, std::io::ErrorKind::PermissionDenied) => TransferErrorKind::PermissionDenied,
            _ => TransferErrorKind::Local,
        };
        TransferError::new(kind, format!("{what}: {error}"))
    }
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TransferError {}
