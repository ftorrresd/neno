//! The Protobuf messages, written as prost structs (there is no `.proto`
//! compiler in the build). The schema they implement, in proto3 syntax:
//!
//! ```proto
//! message Envelope {
//!   uint32 version = 1;     // ENVELOPE_VERSION
//!   uint64 request_id = 2;  // nonzero on requests that want a reply; replies
//!                           // echo it; events and one-way messages carry 0
//!   oneof body {
//!     Input input = 3;
//!     Output output = 4;
//!     Error error = 5;
//!     Hello hello = 6;
//!     Attach attach = 7;
//!     Attached attached = 8;
//!     Detach detach = 9;
//!     Detached detached = 10;
//!     Resize resize = 11;
//!     SessionEnded session_ended = 12;
//!     Resized resized = 20;
//!     SnapshotBegin snapshot_begin = 21;
//!     SnapshotChunk snapshot_chunk = 22;
//!     SnapshotEnd snapshot_end = 23;
//!     GetDigest get_digest = 24;
//!     Digest digest = 25;
//!   }
//! }
//! message Error { ErrorCode code = 1; string message = 2; }
//! message Hello {
//!   string release_id = 1; uint32 protocol_revision = 2;
//!   repeated string capabilities = 3; string snapshot_format = 4;
//! }
//! message Attach {
//!   string session_id = 1; uint32 cols = 2; uint32 rows = 3;
//!   uint64 generation = 4; uint64 sequence = 5; bool plain_output = 6;
//! }
//! message Attached {
//!   string session_id = 1; uint32 cols = 2; uint32 rows = 3;
//!   uint64 generation = 4; uint64 sequence = 5; SyncMethod sync = 6;
//! }
//! message Detach {}
//! message Detached {}
//! message Input { bytes data = 1; }
//! message Output { bytes data = 1; uint64 generation = 2; uint64 sequence = 3; }
//! message Resize { uint32 cols = 1; uint32 rows = 2; }
//! message SessionEnded { optional int32 exit_code = 1; optional int32 signal = 2; }
//! message Resized { uint32 cols = 1; uint32 rows = 2; uint64 generation = 3; uint64 sequence = 4; }
//! enum SyncMethod { SYNC_UNSPECIFIED = 0; SYNC_REPLAY = 1; SYNC_SNAPSHOT = 2; SYNC_PLAIN_OUTPUT = 3; }
//! enum Compression { COMPRESSION_NONE = 0; COMPRESSION_ZLIB = 1; }
//! message SnapshotBegin {
//!   uint64 generation = 1; uint64 sequence = 2; SyncMethod method = 3;
//!   string format = 4; uint32 cols = 5; uint32 rows = 6;
//!   Compression compression = 7; uint64 compressed_len = 8; uint64 len = 9;
//! }
//! message SnapshotChunk { bytes data = 1; }
//! message SnapshotEnd {}
//! message GetDigest {}
//! message Digest { uint64 generation = 1; uint64 sequence = 2; bytes digest = 3; }
//! ```
//!
//! # Events and sync
//!
//! Every [`Output`] and [`Resized`] event carries the Session's generation
//! and a sequence number that grows by one per event within that
//! generation. An [`Attach`] presents the last generation and sequence the
//! attacher has; [`Attached`] says how it catches up ([`SyncMethod`]):
//! replayed events, or a snapshot (`SnapshotBegin`, `SnapshotChunk`s,
//! `SnapshotEnd`) of the state through `sequence`, followed by every later
//! event. A snapshot can also arrive unasked, to re-sync an attacher that
//! fell behind. See `crate::snapshot` for chunking and compression.
//!
//! Field numbers are never reused. New messages and fields only add numbers
//! (ADR 0009).

/// One message on the wire. See the crate docs for how it is framed.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Envelope {
    /// The envelope format version; [`crate::ENVELOPE_VERSION`] today.
    #[prost(uint32, tag = "1")]
    pub version: u32,
    /// Correlates a request with its reply. Requests that want a reply carry
    /// a nonzero ID chosen by the sender, and the reply (or an [`Error`])
    /// carries the same ID. Events and one-way messages carry 0.
    #[prost(uint64, tag = "2")]
    pub request_id: u64,
    /// The message itself. `None` after decoding means a kind of message
    /// this Release doesn't know.
    #[prost(
        oneof = "Body",
        tags = "3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 20, 21, 22, 23, 24, 25"
    )]
    pub body: Option<Body>,
}

/// The kinds of message.
#[derive(Clone, PartialEq, ::prost::Oneof)]
pub enum Body {
    /// Attacher to worker: bytes typed into the Session.
    #[prost(message, tag = "3")]
    Input(Input),
    /// Worker to attacher: bytes the Session's programs wrote.
    #[prost(message, tag = "4")]
    Output(Output),
    /// Either way: a request failed, or a message was refused.
    #[prost(message, tag = "5")]
    Error(Error),
    /// Either way, first: who is speaking.
    #[prost(message, tag = "6")]
    Hello(Hello),
    /// Attacher to worker: start showing the Session.
    #[prost(message, tag = "7")]
    Attach(Attach),
    /// Worker to attacher: the reply to [`Attach`].
    #[prost(message, tag = "8")]
    Attached(Attached),
    /// Attacher to worker: stop showing the Session; it keeps running.
    #[prost(message, tag = "9")]
    Detach(Detach),
    /// Worker to attacher: the reply to [`Detach`]. The worker then closes
    /// the connection.
    #[prost(message, tag = "10")]
    Detached(Detached),
    /// Attacher to worker: the Session's new size.
    #[prost(message, tag = "11")]
    Resize(Resize),
    /// Worker to attacher: the Session's shell exited; the Session is Ended.
    #[prost(message, tag = "12")]
    SessionEnded(SessionEnded),
    /// Worker to attacher: the Session's size changed. An event in the
    /// ordered stream, like [`Output`].
    #[prost(message, tag = "20")]
    Resized(Resized),
    /// Worker to attacher: a snapshot of the Session's screen follows.
    #[prost(message, tag = "21")]
    SnapshotBegin(SnapshotBegin),
    /// Worker to attacher: the next piece of the snapshot.
    #[prost(message, tag = "22")]
    SnapshotChunk(SnapshotChunk),
    /// Worker to attacher: the snapshot is complete.
    #[prost(message, tag = "23")]
    SnapshotEnd(SnapshotEnd),
    /// Attacher to worker: ask for a [`Digest`] of the Session's terminal.
    #[prost(message, tag = "24")]
    GetDigest(GetDigest),
    /// Worker to attacher: the reply to [`GetDigest`].
    #[prost(message, tag = "25")]
    Digest(Digest),
}

/// A failure, with a numeric code a program can act on.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Error {
    /// An [`ErrorCode`]. Codes a Release doesn't know read as
    /// [`ErrorCode::Unspecified`] through [`Error::code`].
    #[prost(enumeration = "ErrorCode", tag = "1")]
    pub code: i32,
    /// A human-readable explanation. Never holds terminal contents.
    #[prost(string, tag = "2")]
    pub message: String,
}

/// Structured error codes. Values are never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ErrorCode {
    /// No code, or a code this Release doesn't know.
    Unspecified = 0,
    /// The frame's payload is not a valid envelope. The next frame can
    /// still be read.
    MalformedFrame = 1,
    /// The length prefix announces more than [`crate::MAX_FRAME_LEN`] bytes.
    /// The sender closes the connection after replying.
    FrameTooLarge = 2,
    /// The envelope's version is not [`crate::ENVELOPE_VERSION`].
    UnsupportedVersion = 3,
    /// The envelope carries no message, or one this Release doesn't know.
    UnknownMessage = 4,
    /// A known message that isn't valid here or now, such as input before
    /// attaching, or a message only the other side sends.
    UnexpectedMessage = 5,
    /// A field holds a value outside its range, such as a zero size.
    InvalidArgument = 6,
    /// There is no Session with that ID (on this machine).
    NoSuchSession = 7,
    /// The Session exists but its worker isn't running.
    SessionNotRunning = 8,
    /// The peer isn't allowed to do this.
    PermissionDenied = 9,
    /// Something failed on the side that sends this.
    Internal = 10,
    /// The attacher fell too far behind the Session's output, even after a
    /// re-sync. The worker closes the connection; attaching again catches up.
    FellBehind = 20,
}

/// The first message each side sends.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Hello {
    /// The sender's Release ID.
    #[prost(string, tag = "1")]
    pub release_id: String,
    /// The bridge protocol revision the sender speaks.
    #[prost(uint32, tag = "2")]
    pub protocol_revision: u32,
    /// Optional features the sender supports.
    #[prost(string, repeated, tag = "3")]
    pub capabilities: Vec<String>,
    /// The libghostty-vt snapshot format the sender reads and writes.
    #[prost(string, tag = "4")]
    pub snapshot_format: String,
}

/// Start showing a Session.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Attach {
    /// The Session to attach.
    #[prost(string, tag = "1")]
    pub session_id: String,
    /// The attacher's width in cells, or 0 to keep the Session's size.
    #[prost(uint32, tag = "2")]
    pub cols: u32,
    /// The attacher's height in cells, or 0 to keep the Session's size.
    #[prost(uint32, tag = "3")]
    pub rows: u32,
    /// The generation of the events the attacher already has, or 0 if it
    /// has none.
    #[prost(uint64, tag = "4")]
    pub generation: u64,
    /// The sequence number of the last event the attacher has applied.
    #[prost(uint64, tag = "5")]
    pub sequence: u64,
    /// Catch up with plain terminal output, never a replay or a snapshot:
    /// for attachers that write to a real terminal.
    #[prost(bool, tag = "6")]
    pub plain_output: bool,
}

/// The reply to [`Attach`]. The catch-up it announces follows, then every
/// later event.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Attached {
    /// The attached Session.
    #[prost(string, tag = "1")]
    pub session_id: String,
    /// The Session's width in cells.
    #[prost(uint32, tag = "2")]
    pub cols: u32,
    /// The Session's height in cells.
    #[prost(uint32, tag = "3")]
    pub rows: u32,
    /// The Session's generation.
    #[prost(uint64, tag = "4")]
    pub generation: u64,
    /// The catch-up starts after this sequence number: replayed events, or
    /// a snapshot of the state through it, are followed by events from
    /// `sequence + 1` on.
    #[prost(uint64, tag = "5")]
    pub sequence: u64,
    /// How the attacher catches up: a [`SyncMethod`].
    #[prost(enumeration = "SyncMethod", tag = "6")]
    pub sync: i32,
}

/// Stop showing the Session. It keeps running.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Detach {}

/// The reply to [`Detach`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Detached {}

/// Bytes for the Session's PTY, as if typed.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Input {
    /// The bytes.
    #[prost(bytes = "vec", tag = "1")]
    pub data: Vec<u8>,
}

/// Bytes the Session's programs wrote to its PTY.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Output {
    /// The bytes.
    #[prost(bytes = "vec", tag = "1")]
    pub data: Vec<u8>,
    /// The Session's generation.
    #[prost(uint64, tag = "2")]
    pub generation: u64,
    /// This event's sequence number within the generation.
    #[prost(uint64, tag = "3")]
    pub sequence: u64,
}

/// A new Session size.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Resize {
    /// Width in cells (at least 1).
    #[prost(uint32, tag = "1")]
    pub cols: u32,
    /// Height in cells (at least 1).
    #[prost(uint32, tag = "2")]
    pub rows: u32,
}

/// The Session's shell exited, so the Session is Ended.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionEnded {
    /// The shell's exit status, if it exited normally.
    #[prost(int32, optional, tag = "1")]
    pub exit_code: Option<i32>,
    /// The signal that killed the shell, if one did.
    #[prost(int32, optional, tag = "2")]
    pub signal: Option<i32>,
}

/// The Session's size changed (an event; [`Resize`] is the request).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Resized {
    /// Width in cells.
    #[prost(uint32, tag = "1")]
    pub cols: u32,
    /// Height in cells.
    #[prost(uint32, tag = "2")]
    pub rows: u32,
    /// The Session's generation.
    #[prost(uint64, tag = "3")]
    pub generation: u64,
    /// This event's sequence number within the generation.
    #[prost(uint64, tag = "4")]
    pub sequence: u64,
}

/// How an attacher catches up with the Session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum SyncMethod {
    /// Not set.
    Unspecified = 0,
    /// The events the attacher missed follow, as [`Output`] and [`Resized`].
    Replay = 1,
    /// A libghostty-vt snapshot follows, in the format both sides named in
    /// their [`Hello`].
    Snapshot = 2,
    /// Plain terminal output follows: bytes that recreate the screen and
    /// scrollback when written to an empty terminal of the snapshot's size.
    PlainOutput = 3,
}

/// How snapshot bytes are compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Compression {
    /// Sent as they are.
    None = 0,
    /// zlib (RFC 1950): deflate with an Adler-32 check.
    Zlib = 1,
}

/// A snapshot of the Session's screen follows, in [`SnapshotChunk`]s.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SnapshotBegin {
    /// The Session's generation.
    #[prost(uint64, tag = "1")]
    pub generation: u64,
    /// The snapshot holds every event up to this sequence number; the
    /// events after it follow the snapshot.
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    /// [`SyncMethod::Snapshot`] or [`SyncMethod::PlainOutput`].
    #[prost(enumeration = "SyncMethod", tag = "3")]
    pub method: i32,
    /// For a libghostty-vt snapshot, its format, as in [`Hello`].
    #[prost(string, tag = "4")]
    pub format: String,
    /// The Session's width in cells when the snapshot was taken.
    #[prost(uint32, tag = "5")]
    pub cols: u32,
    /// The Session's height in cells when the snapshot was taken.
    #[prost(uint32, tag = "6")]
    pub rows: u32,
    /// How the chunks are compressed: a [`Compression`].
    #[prost(enumeration = "Compression", tag = "7")]
    pub compression: i32,
    /// The total size of the chunks' data.
    #[prost(uint64, tag = "8")]
    pub compressed_len: u64,
    /// The size of the snapshot once decompressed.
    #[prost(uint64, tag = "9")]
    pub len: u64,
}

/// The next piece of a snapshot's (compressed) bytes.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SnapshotChunk {
    /// The bytes.
    #[prost(bytes = "vec", tag = "1")]
    pub data: Vec<u8>,
}

/// The snapshot is complete.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SnapshotEnd {}

/// Ask for a [`Digest`] of the Session's terminal.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GetDigest {}

/// A semantic digest of the Session's terminal (`neno_vt::SemanticDigest`)
/// after the event with `sequence`. On an attached connection it arrives
/// after that event, so a replica that has applied everything before it can
/// compare its own digest.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Digest {
    /// The Session's generation.
    #[prost(uint64, tag = "1")]
    pub generation: u64,
    /// The last event the digest covers.
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    /// The 32-byte digest.
    #[prost(bytes = "vec", tag = "3")]
    pub digest: Vec<u8>,
}
