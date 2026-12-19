//! The bridge protocol shared by the Client, the bridge and Session workers.
//!
//! # Framing
//!
//! A connection carries a sequence of frames in each direction. A frame is
//!
//! ```text
//! +-------------------------------+---------------------------+
//! | length: u32, big-endian       | payload: `length` bytes   |
//! +-------------------------------+---------------------------+
//! ```
//!
//! where the payload is one Protobuf-encoded [`Envelope`] and `length` is at
//! most [`MAX_FRAME_LEN`] (1 MiB). Larger data, such as snapshots, is sent in
//! several messages. The envelope carries a format [`version`]
//! ([`ENVELOPE_VERSION`]), a `request_id` that correlates replies with
//! requests, and one message ([`Body`]).
//!
//! # Errors
//!
//! A receiver that can't use a frame replies with an [`Error`] carrying an
//! [`ErrorCode`] and the request ID, when it could read one:
//!
//! - a length over 1 MiB: [`ErrorCode::FrameTooLarge`], then the receiver
//!   closes the connection, because it can't find the next frame;
//! - a payload that isn't an envelope: [`ErrorCode::MalformedFrame`];
//! - another envelope version: [`ErrorCode::UnsupportedVersion`];
//! - no message, or one it doesn't know: [`ErrorCode::UnknownMessage`].
//!
//! Only the first is fatal. [`ProtocolError`] carries these, and
//! [`ProtocolError::to_envelope`] builds the reply.
//!
//! [`version`]: Envelope::version

pub mod capability;
pub mod control;
pub mod environment;
mod frame;
mod messages;
pub mod mux;
pub mod release;
mod snapshot;

pub use frame::{
    FrameError, LENGTH_PREFIX_LEN, MAX_FRAME_LEN, ProtocolError, decode_payload, encode_frame,
    frame_len, read_frame, write_frame,
};
pub use messages::{
    Alert, AlertBell, AlertNotification, Appearance, Attach, Attached, Body, CancelTransfer,
    ClipboardContent, ClipboardLocation, ClipboardWrite, CommandFailed, CommandsRunning,
    Compression, ControlChanged, CreateSession, DescribeSession, Detach, Detached, Diagnose,
    Diagnosis, Digest, Envelope, Error, ErrorCode, FileAck, FileData, Finding, FindingSeverity,
    GetDigest, GetEnd, GetFile, GetReady, GetStorage, Hello, IfExists, Input, Interruption,
    ListSessions, MAX_ALERT_BODY_LEN, MAX_ALERT_TITLE_LEN, MAX_CLIENT_NAME_LEN, MAX_COMMANDS_LEN,
    MAX_FILE_DATA, MAX_RECIPE_NAME_LEN, MAX_SESSION_NAME_LEN, MoveSession, OpenRecipeSession,
    Output, Ping, Pong, PresentationFacts, PromptState, PutDone, PutEnd, PutFile, PutReady,
    RecipeLink, RecipeSessionOpened, ReleasesRemoved, RemoveUnusedReleases, RenameSession, Resize,
    Resized, RunCommands, SessionChanged, SessionCreated, SessionEnded, SessionInfo, SessionList,
    SessionMoved, SessionState, SessionSummary, SnapshotBegin, SnapshotChunk, SnapshotEnd, Storage,
    SyncMethod, TakeControl, Terminate, TransferCancelled,
};
pub use messages::{DownloadRequest, MAX_SEND_PATHS, SendToClient, SentToClient, WorkingDirectory};
pub use messages::{MuxClose, MuxData, MuxEof, MuxExit, MuxHello, MuxOpen, MuxProgram};
pub use snapshot::{
    MAX_SNAPSHOT_LEN, SNAPSHOT_CHUNK_LEN, SnapshotError, SnapshotReceiver, encode_snapshot,
};

/// The revision of the bridge protocol this Release speaks. Within a Client's
/// supported range, a newer revision only adds things (ADR 0009). It is part
/// of the Release identity.
pub const PROTOCOL_REVISION: u32 = 1;

/// The version of the [`Envelope`] format. It changes only if the envelope
/// itself changes incompatibly; new messages and fields don't change it.
pub const ENVELOPE_VERSION: u32 = 1;

impl Envelope {
    /// A request that wants a reply, or a reply, with `request_id`.
    pub fn request(request_id: u64, body: Body) -> Envelope {
        Envelope {
            version: ENVELOPE_VERSION,
            request_id,
            body: Some(body),
        }
    }

    /// An event or one-way message (request ID 0).
    pub fn event(body: Body) -> Envelope {
        Envelope::request(0, body)
    }

    /// An [`Error`] reply to `request_id`.
    pub fn error(request_id: u64, code: ErrorCode, message: impl Into<String>) -> Envelope {
        Envelope::request(
            request_id,
            Body::Error(Error {
                code: code as i32,
                message: message.into(),
            }),
        )
    }
}
