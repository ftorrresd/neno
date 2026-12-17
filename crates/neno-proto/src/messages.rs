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
//!   }
//! }
//! message Error { ErrorCode code = 1; string message = 2; }
//! message Hello {
//!   string release_id = 1; uint32 protocol_revision = 2;
//!   repeated string capabilities = 3; string snapshot_format = 4;
//! }
//! message Attach { string session_id = 1; uint32 cols = 2; uint32 rows = 3; }
//! message Attached { string session_id = 1; uint32 cols = 2; uint32 rows = 3; }
//! message Detach {}
//! message Detached {}
//! message Input { bytes data = 1; }
//! message Output { bytes data = 1; }
//! message Resize { uint32 cols = 1; uint32 rows = 2; }
//! message SessionEnded { optional int32 exit_code = 1; optional int32 signal = 2; }
//! ```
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
    #[prost(oneof = "Body", tags = "3, 4, 5, 6, 7, 8, 9, 10, 11, 12")]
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
}

/// The reply to [`Attach`]. [`Output`] events follow it.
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
