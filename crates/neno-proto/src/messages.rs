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
//!     PresentationFacts presentation_facts = 13;
//!     ClipboardWrite clipboard_write = 14;
//!     DescribeSession describe_session = 30;
//!     SessionInfo session_info = 31;
//!     RenameSession rename_session = 32;
//!     SessionChanged session_changed = 33;
//!     Terminate terminate = 34;
//!   }
//! }
//! message Error { ErrorCode code = 1; string message = 2; }
//! message Hello {
//!   string release_id = 1; uint32 protocol_revision = 2;
//!   repeated string capabilities = 3; string snapshot_format = 4;
//! }
//! message Attach { string session_id = 1; uint32 cols = 2; uint32 rows = 3; }
//! message Attached {
//!   string session_id = 1; uint32 cols = 2; uint32 rows = 3; string name = 30;
//! }
//! message Detach {}
//! message Detached {}
//! message Input { bytes data = 1; }
//! message Output { bytes data = 1; }
//! message Resize { uint32 cols = 1; uint32 rows = 2; }
//! message SessionEnded {
//!   optional int32 exit_code = 1; optional int32 signal = 2; bool terminated = 30;
//! }
//! message DescribeSession {}
//! message SessionInfo {
//!   string session_id = 1; string name = 2; string release_id = 3;
//!   bytes cwd = 4; uint32 attachers = 5;
//! }
//! message RenameSession { string name = 1; }
//! message SessionChanged { string name = 1; }
//! message Terminate {}
//! // Colours are 0xRRGGBB.
//! message PresentationFacts {
//!   uint32 background = 1; uint32 foreground = 2; uint32 cursor = 3;
//!   repeated uint32 palette = 4;  // exactly 256
//!   uint32 cell_width = 5; uint32 cell_height = 6;  // pixels, at least 1
//!   Appearance appearance = 7;
//! }
//! enum Appearance { APPEARANCE_UNSPECIFIED = 0; LIGHT = 1; DARK = 2; }
//! message ClipboardWrite {
//!   ClipboardLocation location = 1;
//!   repeated ClipboardContent contents = 2;  // none: clear the clipboard
//! }
//! enum ClipboardLocation { STANDARD = 0; SELECTION = 1; PRIMARY = 2; }
//! message ClipboardContent { string mime = 1; bytes data = 2; }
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
    #[prost(
        oneof = "Body",
        tags = "3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 30, 31, 32, 33, 34"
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
    /// Worker to attacher: the Session's shell exited or was terminated; the
    /// Session is Ended. Also the reply to [`Terminate`].
    #[prost(message, tag = "12")]
    SessionEnded(SessionEnded),
    /// Attacher in Control to worker: what programs in the Session should
    /// hear when they ask about colours, light or dark, or cell size.
    #[prost(message, tag = "13")]
    PresentationFacts(PresentationFacts),
    /// Worker to the attacher in Control: a program wrote to the clipboard.
    #[prost(message, tag = "14")]
    ClipboardWrite(ClipboardWrite),

    /// To the worker, after `Hello`: what is this Session like now?
    #[prost(message, tag = "30")]
    DescribeSession(DescribeSession),
    /// Worker: the reply to [`DescribeSession`] and [`RenameSession`].
    #[prost(message, tag = "31")]
    SessionInfo(SessionInfo),
    /// To the worker, after `Hello`: give the Session a name.
    #[prost(message, tag = "32")]
    RenameSession(RenameSession),
    /// Worker to attacher: the Session's metadata changed.
    #[prost(message, tag = "33")]
    SessionChanged(SessionChanged),
    /// To the worker, after `Hello`: end the Session's shell and the
    /// programs in it.
    #[prost(message, tag = "34")]
    Terminate(Terminate),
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
    /// The Session's name; empty if it has none.
    #[prost(string, tag = "30")]
    pub name: String,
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

/// The Session's shell exited, or was terminated, so the Session is Ended:
/// its worker has deleted its saved state and is about to exit.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionEnded {
    /// The shell's exit status, if it exited normally.
    #[prost(int32, optional, tag = "1")]
    pub exit_code: Option<i32>,
    /// The signal that killed the shell, if one did.
    #[prost(int32, optional, tag = "2")]
    pub signal: Option<i32>,
    /// Whether the Session ended because something asked to [`Terminate`]
    /// it, rather than because its shell exited by itself.
    #[prost(bool, tag = "30")]
    pub terminated: bool,
}

/// What the worker can't see for itself (ADR 0006): the Theme and font of
/// the Client in Control. Sent right after attaching and whenever a value
/// changes; the worker answers programs' queries from the last facts it got,
/// also while nothing is attached. Colours are `0xRRGGBB`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PresentationFacts {
    /// The default background colour.
    #[prost(uint32, tag = "1")]
    pub background: u32,
    /// The default text colour.
    #[prost(uint32, tag = "2")]
    pub foreground: u32,
    /// The cursor colour.
    #[prost(uint32, tag = "3")]
    pub cursor: u32,
    /// All 256 terminal colours, in index order. Exactly 256 entries.
    #[prost(uint32, repeated, tag = "4")]
    pub palette: Vec<u32>,
    /// The width of a cell in pixels (at least 1).
    #[prost(uint32, tag = "5")]
    pub cell_width: u32,
    /// The height of a cell in pixels (at least 1).
    #[prost(uint32, tag = "6")]
    pub cell_height: u32,
    /// The Theme's light/dark value, an [`Appearance`].
    #[prost(enumeration = "Appearance", tag = "7")]
    pub appearance: i32,
}

/// Whether a Theme is light or dark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Appearance {
    /// Not given: not valid in [`PresentationFacts`].
    Unspecified = 0,
    /// Dark text on a light background.
    Light = 1,
    /// Light text on a dark background.
    Dark = 2,
}

/// A program in the Session wrote to a clipboard (OSC 52). Only the attacher
/// in Control gets it, and it applies it unless clipboard writes are turned
/// off for the Host. Programs can never read the clipboard.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ClipboardWrite {
    /// Which clipboard, a [`ClipboardLocation`].
    #[prost(enumeration = "ClipboardLocation", tag = "1")]
    pub location: i32,
    /// The value, in one or more representations of the same thing. Empty
    /// means "clear this clipboard".
    #[prost(message, repeated, tag = "2")]
    pub contents: Vec<ClipboardContent>,
}

/// The clipboards a program can write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ClipboardLocation {
    /// The ordinary clipboard.
    Standard = 0,
    /// The selection clipboard.
    Selection = 1,
    /// The primary selection.
    Primary = 2,
}

/// One representation of a clipboard value.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ClipboardContent {
    /// Its MIME type, such as `text/plain`.
    #[prost(string, tag = "1")]
    pub mime: String,
    /// The bytes.
    #[prost(bytes = "vec", tag = "2")]
    pub data: Vec<u8>,
}

/// Asks the worker to describe its Session. It may be sent by a connection
/// that has not attached; the reply is a [`SessionInfo`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DescribeSession {}

/// What a Session is like now: the reply to [`DescribeSession`] and to
/// [`RenameSession`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionInfo {
    /// The Session's ID.
    #[prost(string, tag = "1")]
    pub session_id: String,
    /// The Session's name; empty if it has none.
    #[prost(string, tag = "2")]
    pub name: String,
    /// The Release whose worker runs the Session.
    #[prost(string, tag = "3")]
    pub release_id: String,
    /// The shell's working directory, as last known: a path's bytes, which
    /// need not be UTF-8. Empty if unknown.
    #[prost(bytes = "vec", tag = "4")]
    pub cwd: Vec<u8>,
    /// How many connections are attached.
    #[prost(uint32, tag = "5")]
    pub attachers: u32,
}

/// Gives the Session a name, or removes it when `name` is empty. The worker
/// stores it in the Session's metadata, replies with the new
/// [`SessionInfo`], and tells every attacher with [`SessionChanged`]. It
/// may be sent by a connection that has not attached.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct RenameSession {
    /// The new name: at most [`MAX_SESSION_NAME_LEN`] bytes with no control
    /// characters, surrounding whitespace removed. Empty removes the name.
    #[prost(string, tag = "1")]
    pub name: String,
}

/// The most bytes a Session name may have.
pub const MAX_SESSION_NAME_LEN: usize = 256;

/// The Session's metadata changed. Carries the current value of every field,
/// changed or not.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionChanged {
    /// The Session's name; empty if it has none.
    #[prost(string, tag = "1")]
    pub name: String,
}

/// Ends the Session on purpose: the worker hangs up the shell and every
/// program in its process session, kills whatever is left after a grace
/// period, deletes the Session's saved state, and then replies with
/// [`SessionEnded`] (`terminated` set). Attachers get the same event. It
/// may be sent by a connection that has not attached.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Terminate {}
