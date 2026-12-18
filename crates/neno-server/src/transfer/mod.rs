//! `neno-server transfer --stdio`: files between the Client and this Host
//! (ADR 0004), uploads, downloads and Drops, on an SSH channel of their own
//! so bulk data never queues behind a Session's keystrokes.
//!
//! Like the bridge, it speaks framed `neno_proto` envelopes on stdin and
//! stdout, and stdout carries nothing else. After `Hello` it runs one
//! Transfer at a time (see "Transfers" in `neno_proto`'s messages):
//!
//! - **Upload** ([`put`]): the data goes into a private partial file next
//!   to the destination, named after the Client's Transfer ID, so an
//!   interrupted upload resumes from what arrived. At the end the SHA-256
//!   the Client computed must match the file's, which is then made 0600,
//!   synced and renamed into place atomically, never over an existing file
//!   unless the Client said so ([`files::place`]). Drops go into the
//!   Session's Drops folder under the machine's cache directory and count
//!   against the total storage quota.
//! - **Download** ([`get`]): from an offset (resuming), with at most a
//!   window of unacknowledged bytes in flight, so a Transfer never fills
//!   the SSH connection's buffers ahead of keystrokes; the SHA-256 of the
//!   whole file comes last.
//!
//! The process is single-threaded and blocking: it reads a frame, acts,
//! and writes the reply.

pub(crate) mod files;
mod get;
mod put;

use std::fs::File;
use std::io::{self, BufReader};
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::process::ExitCode;

use neno_proto::{
    Body, Envelope, ErrorCode, FrameError, Hello, PROTOCOL_REVISION, ProtocolError,
    TransferCancelled, read_frame, write_frame,
};

use crate::layout::Layout;
use crate::release::ReleaseIdentity;

/// Arguments of `neno-server transfer`.
#[derive(Clone, Debug)]
pub struct TransferArgs {
    /// The most bytes neno's saved state and Drops on this machine may take;
    /// a Drop that would go over it is refused.
    pub storage_quota: u64,
}

/// What to do after a request.
enum Flow {
    Continue,
    /// The Client closed the channel.
    Exit,
}

/// One transfer channel.
struct Server {
    input: BufReader<File>,
    output: File,
    layout: Result<Layout, String>,
    home: Option<PathBuf>,
    storage_quota: u64,
}

/// Runs a transfer channel on stdin and stdout until the Client closes it.
pub fn run(args: TransferArgs) -> ExitCode {
    let (input, output) = match take_stdio() {
        Ok(stdio) => stdio,
        Err(error) => {
            eprintln!("neno-server transfer: cannot use its standard streams: {error}");
            return ExitCode::FAILURE;
        }
    };
    // Whatever this process creates is private, whatever the login's umask.
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let mut server = Server {
        input: BufReader::with_capacity(512 * 1024, input),
        output,
        layout: Layout::from_env().map_err(|error| error.to_string()),
        home: std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute()),
        storage_quota: args.storage_quota,
    };
    server.serve()
}

/// The channel's two ends as files of our own, with fd 1 pointed at
/// `/dev/null` so only frames reach the channel.
fn take_stdio() -> io::Result<(File, File)> {
    let input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    rustix::stdio::dup2_stdout(File::open("/dev/null")?)?;
    Ok((input, output))
}

impl Server {
    fn serve(&mut self) -> ExitCode {
        let mut greeted = false;
        loop {
            let envelope = match self.receive() {
                Ok(Some(envelope)) => envelope,
                Ok(None) => return ExitCode::SUCCESS,
                Err(Received::Refused(error)) => {
                    self.send(&error.to_envelope());
                    if error.is_fatal() {
                        return ExitCode::FAILURE;
                    }
                    continue;
                }
                Err(Received::Io(error)) => {
                    eprintln!("neno-server transfer: reading the channel failed: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let request_id = envelope.request_id;
            let Some(body) = envelope.body else { continue };
            let flow = match (greeted, body) {
                (false, Body::Hello(_)) => {
                    greeted = true;
                    self.send(&Envelope::request(request_id, Body::Hello(own_hello())));
                    Flow::Continue
                }
                (false, _) => {
                    self.refuse(unexpected(request_id, "send hello first"));
                    Flow::Continue
                }
                (true, Body::PutFile(request)) => put::run(self, request_id, &request),
                (true, Body::GetFile(request)) => get::run(self, request_id, &request),
                (true, body) => {
                    self.stray(request_id, body);
                    Flow::Continue
                }
            };
            if let Flow::Exit = flow {
                return ExitCode::SUCCESS;
            }
        }
    }

    /// A message that belongs to no Transfer in progress: data or
    /// acknowledgements of one that failed or ended are dropped quietly.
    fn stray(&mut self, request_id: u64, body: Body) {
        match body {
            Body::FileData(_) | Body::FileAck(_) => {}
            Body::CancelTransfer(_) => self.send(&Envelope::request(
                request_id,
                Body::TransferCancelled(TransferCancelled {}),
            )),
            Body::Error(error) => eprintln!(
                "neno-server transfer: the Client reported error {}: {}",
                error.code, error.message
            ),
            Body::Hello(_) => self.refuse(unexpected(request_id, "hello was already exchanged")),
            Body::PutEnd(_) => self.refuse(unexpected(request_id, "no upload is in progress")),
            _ => self.refuse(unexpected(
                request_id,
                "a transfer channel doesn't take this message",
            )),
        }
    }

    fn receive(&mut self) -> Result<Option<Envelope>, Received> {
        read_frame(&mut self.input).map_err(|error| match error {
            FrameError::Io(error) => Received::Io(error),
            FrameError::Protocol(error) => Received::Refused(error),
        })
    }

    /// Whether a frame can be read without waiting.
    fn input_ready(&self) -> bool {
        if !self.input.buffer().is_empty() {
            return true;
        }
        let fd = self.input.get_ref().as_fd();
        let mut fds = [rustix::event::PollFd::new(
            &fd,
            rustix::event::PollFlags::IN,
        )];
        let zero = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        matches!(rustix::event::poll(&mut fds, Some(&zero)), Ok(n) if n > 0)
    }

    fn send(&mut self, envelope: &Envelope) {
        if let Err(error) = write_frame(&mut self.output, envelope) {
            eprintln!("neno-server transfer: cannot write to the channel: {error}");
        }
    }

    fn refuse(&mut self, error: ProtocolError) {
        self.send(&error.to_envelope());
    }

    fn home(&self, request_id: u64) -> Result<PathBuf, ProtocolError> {
        self.home.clone().ok_or_else(|| {
            ProtocolError::new(
                ErrorCode::Internal,
                request_id,
                "HOME is not set to an absolute path",
            )
        })
    }

    fn layout(&self, request_id: u64) -> Result<&Layout, ProtocolError> {
        self.layout
            .as_ref()
            .map_err(|error| ProtocolError::new(ErrorCode::Internal, request_id, error.clone()))
    }
}

/// Why a frame couldn't be read.
enum Received {
    Refused(ProtocolError),
    Io(io::Error),
}

/// What this channel says about itself.
fn own_hello() -> Hello {
    let release = ReleaseIdentity::current();
    Hello {
        release_id: release.release_id.to_owned(),
        protocol_revision: PROTOCOL_REVISION,
        capabilities: neno_proto::capability::TRANSFER_CHANNEL
            .iter()
            .map(|&capability| capability.to_owned())
            .collect(),
        snapshot_format: release.snapshot_format.to_owned(),
        build_sha256: String::new(),
    }
}

fn unexpected(request_id: u64, message: &str) -> ProtocolError {
    ProtocolError::new(ErrorCode::UnexpectedMessage, request_id, message)
}

fn invalid(request_id: u64, message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::InvalidArgument, request_id, message)
}

/// A failed file operation, as the Client hears it: `what` says which file
/// and what was being done.
fn io_error(request_id: u64, what: &str, error: &io::Error) -> ProtocolError {
    use rustix::io::Errno;
    let errno = error.raw_os_error().map(Errno::from_raw_os_error);
    let code = match (errno, error.kind()) {
        (Some(Errno::NOSPC | Errno::DQUOT), _) => ErrorCode::DiskFull,
        (Some(Errno::ISDIR), _) => ErrorCode::NotAFile,
        (Some(Errno::NOTDIR), _) | (_, io::ErrorKind::NotFound) => ErrorCode::NoSuchFile,
        (Some(Errno::ROFS), _) | (_, io::ErrorKind::PermissionDenied) => {
            ErrorCode::PermissionDenied
        }
        _ => ErrorCode::Internal,
    };
    ProtocolError::new(code, request_id, format!("{what}: {error}"))
}
