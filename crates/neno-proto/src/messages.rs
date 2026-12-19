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
//!     Resized resized = 20;
//!     SnapshotBegin snapshot_begin = 21;
//!     SnapshotChunk snapshot_chunk = 22;
//!     SnapshotEnd snapshot_end = 23;
//!     GetDigest get_digest = 24;
//!     Digest digest = 25;
//!     DescribeSession describe_session = 30;
//!     SessionInfo session_info = 31;
//!     RenameSession rename_session = 32;
//!     SessionChanged session_changed = 33;
//!     Terminate terminate = 34;
//!     TakeControl take_control = 50;
//!     ControlChanged control_changed = 51;
//!     ListSessions list_sessions = 60;
//!     SessionList session_list = 61;
//!     CreateSession create_session = 62;
//!     SessionCreated session_created = 63;
//!     GetStorage get_storage = 64;
//!     Storage storage = 65;
//!     PutFile put_file = 80;
//!     PutReady put_ready = 81;
//!     FileData file_data = 82;
//!     FileAck file_ack = 83;
//!     PutEnd put_end = 84;
//!     PutDone put_done = 85;
//!     GetFile get_file = 86;
//!     GetReady get_ready = 87;
//!     GetEnd get_end = 88;
//!     CancelTransfer cancel_transfer = 89;
//!     TransferCancelled transfer_cancelled = 90;
//!     Ping ping = 100;
//!     Pong pong = 101;
//!     RemoveUnusedReleases remove_unused_releases = 110;
//!     ReleasesRemoved releases_removed = 111;
//!     MoveSession move_session = 120;
//!     SessionMoved session_moved = 121;
//!     Diagnose diagnose = 130;
//!     Diagnosis diagnosis = 131;
//!     Alert alert = 140;
//!     RunCommands run_commands = 141;
//!     CommandsRunning commands_running = 142;
//!     OpenRecipeSession open_recipe_session = 143;
//!     RecipeSessionOpened recipe_session_opened = 144;
//!     WorkingDirectory working_directory = 160;
//!     SendToClient send_to_client = 161;
//!     SentToClient sent_to_client = 162;
//!     DownloadRequest download_request = 163;
//!     MuxHello mux_hello = 170;
//!     MuxOpen mux_open = 171;
//!     MuxData mux_data = 172;
//!     MuxEof mux_eof = 173;
//!     MuxClose mux_close = 174;
//!     MuxExit mux_exit = 175;
//!   }
//! }
//! message Error { ErrorCode code = 1; string message = 2; }
//! message Hello {
//!   string release_id = 1; uint32 protocol_revision = 2;
//!   repeated string capabilities = 3; string snapshot_format = 4;
//!   string build_sha256 = 5;
//! }
//! message Attach {
//!   string session_id = 1; uint32 cols = 2; uint32 rows = 3;
//!   uint64 generation = 4; uint64 sequence = 5; bool plain_output = 6;
//!   string client_name = 50;
//!   uint64 client_id = 100; bool resume = 101;
//!   repeated EnvVar environment = 180;
//! }
//! message Attached {
//!   string session_id = 1; uint32 cols = 2; uint32 rows = 3;
//!   uint64 generation = 4; uint64 sequence = 5; SyncMethod sync = 6;
//!   string name = 30;
//!   uint64 control_token = 50;
//!   string holder = 100;
//!   RecipeLink recipe = 140;
//! }
//! message Detach {}
//! message Detached {}
//! message Input {
//!   bytes data = 1;
//!   uint64 client_id = 50; uint64 control_token = 51;
//!   uint64 generation = 52; uint64 input_id = 53;
//! }
//! message Output { bytes data = 1; uint64 generation = 2; uint64 sequence = 3; }
//! message Resize { uint32 cols = 1; uint32 rows = 2; uint64 control_token = 50; }
//! message SessionEnded {
//!   optional int32 exit_code = 1; optional int32 signal = 2; bool terminated = 30;
//! }
//! message DescribeSession {}
//! message SessionInfo {
//!   string session_id = 1; string name = 2; string release_id = 3;
//!   bytes cwd = 4; uint32 attachers = 5; PromptState prompt = 40;
//!   repeated Alert alerts = 140;
//! }
//! message PromptState {
//!   string shell = 1; uint64 prompts = 2; int32 exit_status = 3;
//!   bool at_prompt = 150;
//! }
//! message RenameSession { string name = 1; string session_id = 60; }
//! message SessionChanged { string name = 1; }
//! message Terminate { string session_id = 60; }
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
//! message TakeControl { uint32 cols = 1; uint32 rows = 2; }
//! message ControlChanged { bool in_control = 1; uint64 control_token = 2; string holder = 3; }
//! message ListSessions {}
//! message SessionList { repeated SessionSummary sessions = 1; }
//! message SessionSummary {
//!   string session_id = 1; string name = 2; SessionState state = 3;
//!   string release_id = 4; bytes cwd = 5; optional uint32 attachers = 6;
//!   uint64 created_at = 7;
//!   Interruption interruption = 130; optional uint64 stopped_at = 131;
//!   RecipeLink recipe = 140; repeated Alert alerts = 141;
//!   optional uint64 attached_at = 142;
//!   bool at_prompt = 150;
//! }
//! enum SessionState { SESSION_STATE_UNSPECIFIED = 0; RUNNING = 1; INTERRUPTED = 2; }
//! enum Interruption {
//!   INTERRUPTION_UNSPECIFIED = 0; REBOOT = 1; STOPPED = 2; KILLED = 3;
//! }
//! message CreateSession {
//!   uint32 cols = 1; uint32 rows = 2; string name = 3;
//!   bytes directory = 140; repeated string commands = 141;
//!   string recipe = 142; string tab = 143;
//!   repeated EnvVar environment = 180;
//! }
//! message EnvVar { bytes name = 1; bytes value = 2; }
//! message RecipeLink { string recipe = 1; string tab = 2; }
//! message SessionCreated { SessionSummary session = 1; }
//! message OpenRecipeSession { CreateSession create = 1; }
//! message RecipeSessionOpened { SessionSummary session = 1; bool created = 2; }
//! message GetStorage {}
//! message Storage { uint64 used = 1; uint64 quota = 2; }
//! message PutFile {
//!   string transfer_id = 1; bytes path = 2; string name = 3; uint64 size = 4;
//!   IfExists if_exists = 5; string drop_session_id = 6; bool restart = 7;
//!   bytes drop_folder = 8; bool drop_folder_new = 9;
//! }
//! enum IfExists { IF_EXISTS_REFUSE = 0; IF_EXISTS_REPLACE = 1; IF_EXISTS_KEEP_BOTH = 2; }
//! message PutReady { uint64 offset = 1; bytes path = 2; }
//! message FileData { uint64 offset = 1; bytes data = 2; }
//! message FileAck { uint64 offset = 1; }
//! message PutEnd { bytes sha256 = 1; }
//! message PutDone { bytes path = 1; uint64 size = 2; }
//! message GetFile {
//!   bytes path = 1; uint64 offset = 2; uint64 window = 3;
//!   uint64 expect_size = 4; uint64 expect_modified_ns = 5;
//! }
//! message GetReady { bytes path = 1; uint64 size = 2; uint64 modified_ns = 3; }
//! message GetEnd { bytes sha256 = 1; }
//! message CancelTransfer {}
//! message TransferCancelled {}
//! message Ping {}
//! message Pong {}
//! message RemoveUnusedReleases {}
//! message ReleasesRemoved { repeated string release_ids = 1; }
//! message MoveSession { string session_id = 1; repeated EnvVar environment = 180; }
//! message SessionMoved { SessionSummary session = 1; }
//! message Diagnose {}
//! message Diagnosis { repeated Finding findings = 1; }
//! message Finding {
//!   string check = 1; FindingSeverity severity = 2; string summary = 3;
//!   string explanation = 4;
//! }
//! enum FindingSeverity {
//!   FINDING_SEVERITY_UNSPECIFIED = 0; OK = 1; WARNING = 2; ERROR = 3;
//! }
//! message Alert {
//!   string title = 1; string body = 2; CommandFailed command_failed = 3;
//!   AlertBell bell = 4; AlertNotification notification = 5;
//! }
//! message AlertBell {}
//! message AlertNotification { string title = 1; string body = 2; }
//! message CommandFailed { string command = 1; int32 exit_status = 2; }
//! message RunCommands { repeated string commands = 1; uint64 control_token = 50; }
//! message CommandsRunning {}
//! message WorkingDirectory { bytes cwd = 1; }
//! message SendToClient { repeated bytes paths = 1; }
//! message SentToClient { string client_name = 1; }
//! message DownloadRequest { repeated bytes paths = 1; }
//! // The mux (`neno-server mux --stdio`, see `crate::mux`).
//! message MuxHello {
//!   string release_id = 1; uint32 mux_revision = 2;
//!   repeated string capabilities = 3; string install_root = 4;
//!   repeated string installed = 5;
//! }
//! message MuxOpen {
//!   uint32 channel = 1; string release_id = 2; MuxProgram program = 3;
//!   uint64 storage_quota = 4;
//! }
//! enum MuxProgram {
//!   MUX_PROGRAM_UNSPECIFIED = 0; MUX_PROGRAM_BRIDGE = 1; MUX_PROGRAM_TRANSFER = 2;
//! }
//! message MuxData { uint32 channel = 1; bytes data = 2; bool stderr = 3; }
//! message MuxEof { uint32 channel = 1; }
//! message MuxClose { uint32 channel = 1; }
//! message MuxExit {
//!   uint32 channel = 1; optional uint32 exit_status = 2; string signal = 3;
//!   string refused = 4;
//! }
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
//! # Starting directory, commands and Alerts
//!
//! A [`CreateSession`] may carry what a Recipe's Tab sets up (ADR 0017): a
//! starting directory for the new shell, commands, and the Recipe's and
//! Tab's names, which the Session keeps in its metadata
//! ([`SessionSummary::recipe`]). The worker types the commands into the
//! shell one at a time, each once the shell's integration reports a prompt
//! that is ready for input, and only while the commands before it
//! succeed. A command that fails raises an [`Alert`]. Commands are never
//! stored: a Recovered Session runs none.
//!
//! An [`Alert`] is the Session asking for the user's attention: a command
//! that failed, the bell, or a desktop-notification sequence (OSC 9,
//! OSC 777) a program sent. Bells within a second of the last one raise
//! none. Attached
//! connections get it as an event, outside the event order of the screen.
//! While nothing is attached, the worker remembers it: listings show it
//! ([`SessionSummary::alerts`]) and the next attach gets it after its
//! catch-up.
//!
//! [`RunCommands`] asks an attached Session to run commands again ("Run
//! Recipe commands again"), under the same rules: the worker types them at
//! the next prompt that is ready for input (at once if the shell is at one
//! and nothing runs), one at a time, stopping at the first that fails. Only
//! the attacher in Control may ask ([`ErrorCode::NotInControl`]), only in a
//! Session a Recipe created ([`ErrorCode::NoRecipe`]), and not while a run
//! is still in progress ([`ErrorCode::RunInProgress`]). The reply is
//! [`CommandsRunning`]. Recovery never runs commands by itself.
//!
//! # Control
//!
//! One attacher at a time holds Control of a Session: the right to type
//! into it and set its size. Every [`Attach`] takes it; [`Attached`] carries
//! the new holder's `control_token`, and every other attacher gets a
//! [`ControlChanged`] event saying it is read-only now and who holds Control
//! (the holder's `client_name`). A read-only attacher takes Control back with
//! [`TakeControl`]. When the holder leaves, Control passes to the attacher
//! that held it most recently before, which hears so in a `ControlChanged`
//! event.
//!
//! A Client attaching again by itself after a dropped link sets
//! `Attach.resume`: that attach takes Control only if no other Client
//! holds it, so a Client that was read-only stays read-only and one that
//! held Control gets it back from its own dead connection. Otherwise its
//! `Attached` carries no token and names the `holder`, and the Session
//! keeps its size.
//!
//! Only the holder's [`Input`], [`Resize`] and [`PresentationFacts`] are
//! taken; anyone else's are refused with [`ErrorCode::NotInControl`]. Input
//! and resizes carry the holder's token, so nothing sent under an earlier
//! grant of Control is applied. Each [`Input`] also carries the Client's ID,
//! the Session's generation and an input ID that grows with every input the
//! Client sends, across connections. The worker considers each input ID of
//! a Client once: a repeat is dropped without a reply, whatever happened to
//! the first, so input whose delivery was uncertain is never applied twice
//! even if it is sent again. Only input from the holder counts: input
//! refused for Control uses up no input ID. Input from another generation is refused with
//! [`ErrorCode::GenerationMismatch`]. Whoever gains Control should send its
//! size (unless its `TakeControl` carried it) and its presentation facts.
//! [`crate::control::Control`] keeps track of all this on the attacher's
//! side.
//!
//! # The bridge
//!
//! `neno-server bridge --stdio` speaks this protocol on its standard input
//! and output, over an SSH exec channel; its stdout carries nothing but
//! frames. After `Hello` (whose `capabilities` list what the bridge offers,
//! see [`crate::capability`]) a channel is one of two kinds, decided by its
//! first request:
//!
//! - **A control channel** asks about the Host's Sessions: [`ListSessions`],
//!   [`CreateSession`], [`GetStorage`], and [`RenameSession`] or
//!   [`Terminate`] with a `session_id`; about its Releases:
//!   [`RemoveUnusedReleases`] and [`MoveSession`]; and what may keep neno
//!   from working there: [`Diagnose`]. Requests are answered in any order,
//!   each by its `request_id`. A bridge serves at most 16 at once and
//!   refuses more with [`ErrorCode::Busy`]. Each has a deadline on both
//!   sides: the Client gives up on a reply after its request timeout, and
//!   the bridge bounds what it waits for (a worker's reply, a new worker
//!   becoming ready, a child process). No request can be cancelled: one
//!   the Client gave up on still runs to its end on the Host (a Session
//!   it created stays), and its late reply is dropped.
//! - **A terminal channel** starts with [`Attach`]. The bridge finds the
//!   Session's worker, Recovering the Session first if it is Interrupted,
//!   and from then on the channel carries that worker's connection as it is:
//!   `Attached`, the catch-up, events, input, `Detach`. When the worker
//!   closes the connection (after `Detached`, `SessionEnded` or
//!   `FellBehind`), the bridge exits and the channel closes. A refused
//!   `Attach` leaves the channel as it was.
//!
//! Each Session is served by the bridge of the Release that runs it (ADR
//! 0009), so a Host may have bridges of several Releases at once. A bridge
//! refuses to attach a running Session of another Release
//! ([`ErrorCode::OtherRelease`]); an Interrupted Session it Recovers onto its
//! own Release, so Clients attach Interrupted Sessions through the bridge
//! of the newest Release installed. A running Session moves to a newer
//! Release only when asked ([`MoveSession`]). Two builds may carry one
//! Release ID (a rebuild, or another Client's binary under that ID): a
//! worker's `Hello` names its build (`build_sha256`), and the bridge refuses
//! to pipe to a worker of another build ([`ErrorCode::OtherBuild`]), which
//! attaching again won't change.
//!
//! # Transfers
//!
//! `neno-server transfer --stdio` moves files between the Client and the
//! Host on an SSH channel of its own (ADR 0004), so bulk data never queues
//! behind keystrokes on a terminal channel. After `Hello` (capability
//! [`crate::capability::TRANSFER`]) it runs one Transfer at a time; every
//! message of a Transfer carries the `request_id` of the request that
//! started it.
//!
//! - **Upload:** [`PutFile`] → [`PutReady`] (`offset`: bytes already there
//!   from an interrupted attempt with the same `transfer_id`), then
//!   [`FileData`] from that offset, each answered by a [`FileAck`] once
//!   written, then [`PutEnd`] with the SHA-256 of the whole file. The Host
//!   checks the digest, makes the file private (0600) and renames it into
//!   place atomically, never over an existing file unless [`IfExists`]
//!   says so, and replies [`PutDone`].
//! - **Download:** [`GetFile`] (from `offset`, resuming) → [`GetReady`],
//!   then [`FileData`] while the Client's [`FileAck`]s keep at most
//!   `window` bytes unacknowledged, then [`GetEnd`] with the SHA-256 of the
//!   whole file.
//! - [`CancelTransfer`] stops the Transfer and deletes its partial file;
//!   [`TransferCancelled`] says nothing more of it follows.
//!
//! A refusal or failure is an [`Error`] with the Transfer's `request_id`.
//!
//! # Files to and from where the shell is
//!
//! A worker tells its attachers the directory its shell is working in, as
//! the shell's integration reports it at a prompt ([`WorkingDirectory`]):
//! after an attach's catch-up, once the shell has reported one, and
//! whenever a prompt reports another. A Client uploads there on Shift+drop.
//!
//! `neno get FILE...` inside a Session asks the Client in Control to
//! download files: the `neno` command connects to its Session's worker,
//! says `Hello` and sends [`SendToClient`] with the files' absolute paths.
//! The worker passes them on to the attacher in Control as a
//! [`DownloadRequest`] event, if that attacher announced
//! [`crate::capability::DOWNLOAD_REQUESTS`] in its `Hello`, and replies
//! [`SentToClient`]; with no such attacher it refuses with
//! [`ErrorCode::NoClient`]. The Client then downloads them over its own
//! transfer channel.
//!
//! # The mux
//!
//! `neno-server mux --stdio` carries many channels, each running a bridge
//! or a transfer channel, over the one stream of a Client's `ssh` run
//! (ADR 0018), with the `Mux*` messages: see [`crate::mux`].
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
        tags = "3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 20, 21, 22, 23, 24, 25, 30, 31, 32, 33, 34, 50, 51, 60, 61, 62, 63, 64, 65, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 100, 101, 110, 111, 120, 121, 130, 131, 140, 141, 142, 143, 144, 160, 161, 162, 163, 170, 171, 172, 173, 174, 175"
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

    /// Read-only attacher to worker: give me Control. The reply is a
    /// [`ControlChanged`].
    #[prost(message, tag = "50")]
    TakeControl(TakeControl),
    /// Worker to attacher: who holds Control now. Also the reply to
    /// [`TakeControl`].
    #[prost(message, tag = "51")]
    ControlChanged(ControlChanged),

    /// Client to bridge: which Sessions does this machine have? The reply
    /// is a [`SessionList`].
    #[prost(message, tag = "60")]
    ListSessions(ListSessions),
    /// Bridge to Client: the reply to [`ListSessions`].
    #[prost(message, tag = "61")]
    SessionList(SessionList),
    /// Client to bridge: start a new Session. The reply is a
    /// [`SessionCreated`].
    #[prost(message, tag = "62")]
    CreateSession(CreateSession),
    /// Bridge to Client: the reply to [`CreateSession`].
    #[prost(message, tag = "63")]
    SessionCreated(SessionCreated),
    /// Client to bridge: how much storage does neno use on this machine?
    /// The reply is a [`Storage`].
    #[prost(message, tag = "64")]
    GetStorage(GetStorage),
    /// Bridge to Client: the reply to [`GetStorage`].
    #[prost(message, tag = "65")]
    Storage(Storage),

    /// Client to a transfer channel: upload a file. The reply is a
    /// [`PutReady`].
    #[prost(message, tag = "80")]
    PutFile(PutFile),
    /// Transfer channel to Client: the reply to [`PutFile`]; send the data.
    #[prost(message, tag = "81")]
    PutReady(PutReady),
    /// Either way: the next piece of a file.
    #[prost(message, tag = "82")]
    FileData(FileData),
    /// Either way: the file's bytes up to `offset` are written.
    #[prost(message, tag = "83")]
    FileAck(FileAck),
    /// Client to a transfer channel: the upload's data is complete. The
    /// reply is a [`PutDone`].
    #[prost(message, tag = "84")]
    PutEnd(PutEnd),
    /// Transfer channel to Client: the uploaded file is in place.
    #[prost(message, tag = "85")]
    PutDone(PutDone),
    /// Client to a transfer channel: download a file. The reply is a
    /// [`GetReady`], then the data.
    #[prost(message, tag = "86")]
    GetFile(GetFile),
    /// Transfer channel to Client: the reply to [`GetFile`].
    #[prost(message, tag = "87")]
    GetReady(GetReady),
    /// Transfer channel to Client: the download's data is complete.
    #[prost(message, tag = "88")]
    GetEnd(GetEnd),
    /// Client to a transfer channel: stop the Transfer and delete its
    /// partial file. The reply is a [`TransferCancelled`].
    #[prost(message, tag = "89")]
    CancelTransfer(CancelTransfer),
    /// Transfer channel to Client: the reply to [`CancelTransfer`].
    #[prost(message, tag = "90")]
    TransferCancelled(TransferCancelled),

    /// Client to bridge: the Client's heartbeat. The reply is a [`Pong`].
    #[prost(message, tag = "100")]
    Ping(Ping),
    /// Bridge to Client: the reply to [`Ping`].
    #[prost(message, tag = "101")]
    Pong(Pong),

    /// Client to bridge: delete the Releases no Session uses any more. The
    /// reply is a [`ReleasesRemoved`].
    #[prost(message, tag = "110")]
    RemoveUnusedReleases(RemoveUnusedReleases),
    /// Bridge to Client: the reply to [`RemoveUnusedReleases`].
    #[prost(message, tag = "111")]
    ReleasesRemoved(ReleasesRemoved),

    /// Client to bridge: Move a Session onto the bridge's Release. The
    /// reply is a [`SessionMoved`].
    #[prost(message, tag = "120")]
    MoveSession(MoveSession),
    /// Bridge to Client: the reply to [`MoveSession`].
    #[prost(message, tag = "121")]
    SessionMoved(SessionMoved),

    /// Client to bridge: what may keep neno from working on this machine?
    /// The reply is a [`Diagnosis`].
    #[prost(message, tag = "130")]
    Diagnose(Diagnose),
    /// Bridge to Client: the reply to [`Diagnose`].
    #[prost(message, tag = "131")]
    Diagnosis(Diagnosis),

    /// Worker to attacher: the Session asks for the user's attention. Not
    /// part of the screen's event order; remembered while nothing is
    /// attached and sent to the next attacher after its catch-up.
    #[prost(message, tag = "140")]
    Alert(Alert),
    /// Attacher to worker: run these commands in the Session again. The
    /// reply is [`CommandsRunning`].
    #[prost(message, tag = "141")]
    RunCommands(RunCommands),
    /// Worker to attacher: the reply to [`RunCommands`]; the runner has the
    /// commands.
    #[prost(message, tag = "142")]
    CommandsRunning(CommandsRunning),

    /// Client to bridge: the Session of a Recipe's Tab, created only if
    /// none records that Recipe and Tab. The reply is a
    /// [`RecipeSessionOpened`].
    #[prost(message, tag = "143")]
    OpenRecipeSession(OpenRecipeSession),
    /// Bridge to Client: the reply to [`OpenRecipeSession`].
    #[prost(message, tag = "144")]
    RecipeSessionOpened(RecipeSessionOpened),

    /// Worker to attacher: the directory the Session's shell works in, as
    /// its integration reported it at a prompt. Not part of the screen's
    /// event order.
    #[prost(message, tag = "160")]
    WorkingDirectory(WorkingDirectory),
    /// `neno get` to its Session's worker, after `Hello`: ask the Client in
    /// Control to download these files. The reply is [`SentToClient`].
    #[prost(message, tag = "161")]
    SendToClient(SendToClient),
    /// Worker: the reply to [`SendToClient`].
    #[prost(message, tag = "162")]
    SentToClient(SentToClient),
    /// Worker to the attacher in Control: a program in the Session (`neno
    /// get`) asks for these files to be downloaded.
    #[prost(message, tag = "163")]
    DownloadRequest(DownloadRequest),

    /// Mux to Client, first: what the mux is (see [`crate::mux`]).
    #[prost(message, tag = "170")]
    MuxHello(MuxHello),
    /// Client to mux: start a program on a new channel.
    #[prost(message, tag = "171")]
    MuxOpen(MuxOpen),
    /// Either way: bytes of a channel's stdin (Client to mux) or of its
    /// stdout or stderr (mux to Client).
    #[prost(message, tag = "172")]
    MuxData(MuxData),
    /// Client to mux: the channel's stdin ends.
    #[prost(message, tag = "173")]
    MuxEof(MuxEof),
    /// Client to mux: the Client is done with the channel.
    #[prost(message, tag = "174")]
    MuxClose(MuxClose),
    /// Mux to Client: the channel's program ended, or never started;
    /// nothing more of the channel follows.
    #[prost(message, tag = "175")]
    MuxExit(MuxExit),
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
    /// The sender doesn't hold Control of the Session (or named a token from
    /// an earlier grant of it), so it can't type or set the size.
    NotInControl = 50,
    /// The input belongs to another generation of the Session than the one
    /// running: it was meant for a Session that has since been Recovered.
    GenerationMismatch = 51,
    /// neno's saved state on this machine takes more than the total storage
    /// quota, so no new Session is started until some are terminated.
    StorageFull = 60,
    /// The Transfer's destination exists, and the request didn't say to
    /// replace it or keep both.
    FileExists = 80,
    /// The file that arrived doesn't have the SHA-256 the sender computed;
    /// it was thrown away.
    DigestMismatch = 81,
    /// The destination's file system (or the user's disk quota there) has
    /// no room for the file.
    DiskFull = 82,
    /// The file, or the directory it should go into, doesn't exist.
    NoSuchFile = 83,
    /// The path names something other than a regular file, such as a
    /// directory.
    NotAFile = 84,
    /// The file changed since an interrupted Transfer started, so it can't
    /// be resumed: start again from the beginning.
    FileChanged = 85,
    /// The Session runs on another `neno-server` Release than the bridge
    /// asked: attach it through that Release's bridge (ADR 0009).
    OtherRelease = 110,
    /// The Session's commands are still being run: a request to run
    /// commands waits until that run has finished, failed or given up.
    RunInProgress = 140,
    /// The Session wasn't created by a Recipe, so it has no commands to run
    /// again.
    NoRecipe = 141,
    /// No attacher in Control can take the request: nothing is attached,
    /// or the Client in Control is too old for it (`neno get`).
    NoClient = 160,
    /// The Session's worker runs another `neno-server` build that carries
    /// the same Release ID as the bridge (a rebuilt or replaced binary):
    /// the two may not speak the same wire format, so the bridge refuses
    /// to pipe to it. Attaching again won't help.
    OtherBuild = 180,
    /// The bridge has as many control requests in flight as it serves at
    /// once: try again after one finished.
    Busy = 181,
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
    /// The SHA-256 of the sender's `neno-server` executable, when the
    /// sender is a worker: two builds may carry the same Release ID, and a
    /// bridge pipes only to a worker of its own build. Empty from older
    /// Releases and from Clients.
    #[prost(string, tag = "5")]
    pub build_sha256: String,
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
    /// The name of the attacher's computer, which other attachers see while
    /// this one holds Control: at most [`MAX_CLIENT_NAME_LEN`] bytes with no
    /// control characters. May be empty.
    #[prost(string, tag = "50")]
    pub client_name: String,
    /// The attaching Client's ID, as its [`Input`] carries it; 0 if not
    /// given. Lets the worker tell this Client's earlier connections from
    /// other Clients'.
    #[prost(uint64, tag = "100")]
    pub client_id: u64,
    /// This attach resumes after a dropped link: it takes Control only if
    /// no other Client holds it (nobody does, or the holder is an earlier
    /// connection of the same `client_id`). Otherwise the attacher is
    /// read-only and the Session keeps its size. Workers before this field
    /// take Control on every attach.
    #[prost(bool, tag = "101")]
    pub resume: bool,
    /// The Local Host's environment, for the shell of a Session this attach
    /// Recovers (see [`crate::environment`]); empty from any other Client, and
    /// ignored by any other bridge. At most
    /// [`crate::environment::MAX_ENVIRONMENT_LEN`] bytes. Never stored.
    #[prost(message, repeated, tag = "180")]
    pub environment: Vec<crate::environment::EnvVar>,
}

/// The most bytes [`Attach::client_name`] may have.
pub const MAX_CLIENT_NAME_LEN: usize = 256;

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
    /// The Session's name; empty if it has none.
    #[prost(string, tag = "30")]
    pub name: String,
    /// The attacher holds Control now: the token its [`Input`] and
    /// [`Resize`] carry. 0 if a resumed attach left Control with another
    /// Client.
    #[prost(uint64, tag = "50")]
    pub control_token: u64,
    /// While `control_token` is 0: the name of the computer that holds
    /// Control.
    #[prost(string, tag = "100")]
    pub holder: String,
    /// The Recipe and Tab that created the Session, if one did (ADR 0017):
    /// what "Run Recipe commands again" runs. Absent from Releases before
    /// Recipes.
    #[prost(message, optional, tag = "140")]
    pub recipe: Option<RecipeLink>,
}

/// Stop showing the Session. It keeps running.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Detach {}

/// The reply to [`Detach`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Detached {}

/// Bytes for the Session's PTY, as if typed. Taken only from the attacher in
/// Control, once (see "Control" in the module docs).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Input {
    /// The bytes.
    #[prost(bytes = "vec", tag = "1")]
    pub data: Vec<u8>,
    /// The sending Client's ID: random, not 0, the same for as long as the
    /// Client runs.
    #[prost(uint64, tag = "50")]
    pub client_id: u64,
    /// The token the sender got when it took Control.
    #[prost(uint64, tag = "51")]
    pub control_token: u64,
    /// The generation of the Session the input is meant for.
    #[prost(uint64, tag = "52")]
    pub generation: u64,
    /// Grows by at least one with every input the Client sends to the
    /// Session, over any connection; starts at 1.
    #[prost(uint64, tag = "53")]
    pub input_id: u64,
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

/// A new Session size, from the attacher in Control.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Resize {
    /// Width in cells (at least 1).
    #[prost(uint32, tag = "1")]
    pub cols: u32,
    /// Height in cells (at least 1).
    #[prost(uint32, tag = "2")]
    pub rows: u32,
    /// The token the sender got when it took Control.
    #[prost(uint64, tag = "50")]
    pub control_token: u64,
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
    /// What the shell's integration last reported at a prompt; absent until
    /// it has reported one, and for shells without an integration.
    #[prost(message, optional, tag = "40")]
    pub prompt: Option<PromptState>,
    /// The Alerts the worker remembers: those raised while nothing was
    /// attached, oldest first.
    #[prost(message, repeated, tag = "140")]
    pub alerts: Vec<Alert>,
}

/// What a Session's shell integration reports at each prompt, as the worker
/// last heard it.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PromptState {
    /// The shell whose integration reports: `bash`.
    #[prost(string, tag = "1")]
    pub shell: String,
    /// How many prompts the shell has reported. Each prompt counts, an
    /// empty command line too.
    #[prost(uint64, tag = "2")]
    pub prompts: u64,
    /// The exit status of the last command, as the prompt saw it (`$?`).
    #[prost(int32, tag = "3")]
    pub exit_status: i32,
    /// Whether the shell waits at its prompt now: it reported one and no
    /// program it started reads the terminal (none is in the terminal's
    /// foreground). `false` while a command runs, and from Releases that
    /// don't say.
    #[prost(bool, tag = "150")]
    pub at_prompt: bool,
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
    /// On a bridge's control channel: the Session to rename. A worker
    /// renames its own Session and ignores this.
    #[prost(string, tag = "60")]
    pub session_id: String,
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
pub struct Terminate {
    /// On a bridge's control channel: the Session to terminate. A worker
    /// terminates its own Session and ignores this.
    #[prost(string, tag = "60")]
    pub session_id: String,
}

/// Moves Control of the Session to the attacher that sends it, and sets the
/// Session to its size. The reply is a [`ControlChanged`] with the new token;
/// every other attacher gets a `ControlChanged` event.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct TakeControl {
    /// The attacher's width in cells, or 0 to keep the Session's size.
    #[prost(uint32, tag = "1")]
    pub cols: u32,
    /// The attacher's height in cells, or 0 to keep the Session's size.
    #[prost(uint32, tag = "2")]
    pub rows: u32,
}

/// Who holds Control of the Session now, as the recipient sees it.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ControlChanged {
    /// Whether the recipient holds Control. If not, it is read-only.
    #[prost(bool, tag = "1")]
    pub in_control: bool,
    /// When the recipient holds Control: the token its [`Input`] and
    /// [`Resize`] carry. Otherwise 0.
    #[prost(uint64, tag = "2")]
    pub control_token: u64,
    /// The `client_name` the holder attached with; empty if it gave none.
    #[prost(string, tag = "3")]
    pub holder: String,
}

/// Asks a bridge for every Session on its machine.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ListSessions {}

/// Every Session on the bridge's machine, oldest first.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionList {
    /// The Sessions.
    #[prost(message, repeated, tag = "1")]
    pub sessions: Vec<SessionSummary>,
}

/// One Session, as a bridge lists it.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionSummary {
    /// The Session's ID.
    #[prost(string, tag = "1")]
    pub session_id: String,
    /// The Session's name; empty if it has none.
    #[prost(string, tag = "2")]
    pub name: String,
    /// Its lifecycle state: a [`SessionState`].
    #[prost(enumeration = "SessionState", tag = "3")]
    pub state: i32,
    /// The Release whose worker runs (or ran) the Session.
    #[prost(string, tag = "4")]
    pub release_id: String,
    /// The shell's working directory, as last known: a path's bytes. Empty
    /// if unknown.
    #[prost(bytes = "vec", tag = "5")]
    pub cwd: Vec<u8>,
    /// How many connections are attached, if its worker said.
    #[prost(uint32, optional, tag = "6")]
    pub attachers: Option<u32>,
    /// When the Session was created, in seconds since the Unix epoch.
    #[prost(uint64, tag = "7")]
    pub created_at: u64,
    /// What Interrupted it: an [`Interruption`]. Unspecified while it runs,
    /// and from Releases before the `doctor` capability.
    #[prost(enumeration = "Interruption", tag = "130")]
    pub interruption: i32,
    /// When SIGTERM stopped its worker, in seconds since the Unix epoch,
    /// if it was [`Interruption::Stopped`].
    #[prost(uint64, optional, tag = "131")]
    pub stopped_at: Option<u64>,
    /// The Recipe and Tab that created the Session, if one did.
    #[prost(message, optional, tag = "140")]
    pub recipe: Option<RecipeLink>,
    /// The Alerts its worker remembers: those raised while nothing was
    /// attached, oldest first.
    #[prost(message, repeated, tag = "141")]
    pub alerts: Vec<Alert>,
    /// When something last attached to it, in seconds since the Unix
    /// epoch; absent if nothing ever did.
    #[prost(uint64, optional, tag = "142")]
    pub attached_at: Option<u64>,
    /// Whether its shell waits at its prompt now, as its shell integration
    /// and the terminal's foreground say ([`PromptState::at_prompt`]).
    /// `false` while a program runs, for a shell without an integration,
    /// an Interrupted Session, and from Releases that don't say.
    #[prost(bool, tag = "150")]
    pub at_prompt: bool,
}

/// What Interrupted a Session: how its worker stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Interruption {
    /// It isn't Interrupted, or the bridge didn't say.
    Unspecified = 0,
    /// The Host rebooted since its worker started.
    Reboot = 1,
    /// SIGTERM stopped its worker while the Host kept running: someone did,
    /// or a host policy that ends processes at logout.
    Stopped = 2,
    /// Its worker died without a word while the Host kept running: SIGKILL,
    /// running out of memory, or a crash.
    Killed = 3,
}

/// A Session's lifecycle state, as a bridge sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum SessionState {
    /// Not given, or a state this Release doesn't know.
    Unspecified = 0,
    /// Its worker runs. With nothing attached it is detached, not Ended.
    Running = 1,
    /// Its shell is gone (its Host rebooted, or its worker died) but its
    /// saved state is there. Attaching it Recovers it.
    Interrupted = 2,
}

/// Asks a bridge to start a new Session running the user's login shell.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct CreateSession {
    /// Width in cells until something attaches (1 to 4096).
    #[prost(uint32, tag = "1")]
    pub cols: u32,
    /// Height in cells until something attaches (1 to 4096).
    #[prost(uint32, tag = "2")]
    pub rows: u32,
    /// The Session's name; empty for none.
    #[prost(string, tag = "3")]
    pub name: String,
    /// Where the shell starts, as written: a path's bytes; `~` is the home
    /// directory, and a relative path starts there. Empty: the home
    /// directory. If it isn't a directory the shell can enter, the shell
    /// starts in the home directory, the screen says so, and no command is
    /// typed.
    #[prost(bytes = "vec", tag = "140")]
    pub directory: Vec<u8>,
    /// Commands the worker types into the shell, in order, each at a fresh
    /// prompt once the one before it succeeded. None may be blank or hold
    /// a control character (a line break or tab included), and together
    /// they hold at most [`MAX_COMMANDS_LEN`] bytes. Shells without neno's
    /// integration (anything but bash and zsh) get them listed on the
    /// screen instead. They are never stored.
    #[prost(string, repeated, tag = "141")]
    pub commands: Vec<String>,
    /// The Recipe that creates the Session, with `tab`; both empty for
    /// none. ASCII letters, digits, `-` and `_`, at most
    /// [`MAX_RECIPE_NAME_LEN`] bytes each.
    #[prost(string, tag = "142")]
    pub recipe: String,
    /// The Recipe's Tab that creates the Session.
    #[prost(string, tag = "143")]
    pub tab: String,
    /// The Local Host's environment, for the new Session's shell (see
    /// [`crate::environment`]); empty from any other Client, and
    /// ignored by any other bridge. At most
    /// [`crate::environment::MAX_ENVIRONMENT_LEN`] bytes. Never stored.
    #[prost(message, repeated, tag = "180")]
    pub environment: Vec<crate::environment::EnvVar>,
}

/// The most bytes a new Session's commands may have together.
pub const MAX_COMMANDS_LEN: usize = 64 * 1024;

/// The most bytes a Recipe's or a Tab's name may have.
pub const MAX_RECIPE_NAME_LEN: usize = 256;

/// The Recipe and Tab that created a Session (ADR 0017). Opening the
/// Recipe again finds the Session by these, whatever its name is now.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct RecipeLink {
    /// The Recipe's name.
    #[prost(string, tag = "1")]
    pub recipe: String,
    /// The Tab's name, unique within its Recipe.
    #[prost(string, tag = "2")]
    pub tab: String,
}

/// The reply to [`CreateSession`]: the new Session, running and detached.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionCreated {
    /// The new Session.
    #[prost(message, optional, boxed, tag = "1")]
    pub session: Option<Box<SessionSummary>>,
}

/// Asks a bridge for the Session of a Recipe's Tab (ADR 0017): a Session
/// that records the Recipe and Tab of `create` (the most recently attached,
/// if an earlier race left several), else a new one created as `create`
/// says. The bridge decides under a lock on its machine for that Recipe and
/// Tab, so two Clients asking at once get the same Session.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct OpenRecipeSession {
    /// The Session to create if none matches. Its `recipe` and `tab` must
    /// be set.
    #[prost(message, optional, tag = "1")]
    pub create: Option<CreateSession>,
}

/// The reply to [`OpenRecipeSession`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct RecipeSessionOpened {
    /// The Session: running, or Interrupted if an existing one is.
    #[prost(message, optional, boxed, tag = "1")]
    pub session: Option<Box<SessionSummary>>,
    /// Whether the bridge created it now (so its commands run), rather than
    /// finding it.
    #[prost(bool, tag = "2")]
    pub created: bool,
}

/// Asks a bridge how much storage neno's saved state takes on its machine.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GetStorage {}

/// The reply to [`GetStorage`]. While `used` is over `quota`, the bridge
/// refuses to create Sessions ([`ErrorCode::StorageFull`]).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Storage {
    /// Bytes of saved state (Session state and cache) on this machine.
    #[prost(uint64, tag = "1")]
    pub used: u64,
    /// The total storage quota in bytes.
    #[prost(uint64, tag = "2")]
    pub quota: u64,
}

/// Uploads a file to the Host. The reply is a [`PutReady`], or an
/// [`Error`]: [`ErrorCode::FileExists`] before any data is sent if the
/// destination exists and `if_exists` is [`IfExists::Refuse`],
/// [`ErrorCode::StorageFull`] for a Drop over the total storage quota,
/// [`ErrorCode::DiskFull`], [`ErrorCode::NoSuchFile`],
/// [`ErrorCode::PermissionDenied`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PutFile {
    /// Chosen by the Client, the same on every attempt of one Transfer: an
    /// interrupted attempt's partial file is found by it. 8 to 64 ASCII
    /// letters, digits and `-`.
    #[prost(string, tag = "1")]
    pub transfer_id: String,
    /// Where the file goes: an existing directory (the file goes inside it,
    /// as `name`), or the file's own path in an existing directory.
    /// Absolute, `~`, `~/...`, or relative to the home directory; empty for
    /// the home directory. A path's bytes, which need not be UTF-8.
    #[prost(bytes = "vec", tag = "2")]
    pub path: Vec<u8>,
    /// The file's name when `path` is a directory (or for a Drop): one path
    /// component.
    #[prost(string, tag = "3")]
    pub name: String,
    /// The file's size in bytes.
    #[prost(uint64, tag = "4")]
    pub size: u64,
    /// What to do if the destination exists: an [`IfExists`].
    #[prost(enumeration = "IfExists", tag = "5")]
    pub if_exists: i32,
    /// When set, the file is a Drop for this Session: it goes into the
    /// Session's private Drops folder in the machine's cache directory and
    /// counts against the total storage quota. `path` is ignored.
    #[prost(string, tag = "6")]
    pub drop_session_id: String,
    /// Throw away what an interrupted attempt left, and start from the
    /// beginning (the source changed).
    #[prost(bool, tag = "7")]
    pub restart: bool,
    /// For a Drop: the folder inside the Session's Drops folder the file
    /// goes into, relative (`shots/2024`), created private if missing; empty
    /// for the Drops folder itself. A folder Dropped whole keeps its layout
    /// this way. Only a transfer channel that announces
    /// [`crate::capability::DROP_FOLDERS`] reads it: an older one would put
    /// the file in the Drops folder itself.
    #[prost(bytes = "vec", tag = "8")]
    pub drop_folder: Vec<u8>,
    /// For a Drop into `drop_folder`: the folder's first part is made
    /// anew, never shared with an earlier Drop. When that name is taken it
    /// gets the next free one, as a file kept beside another does
    /// (`project-1`, `project-2`, …); `PutDone.path` says which. A retry of
    /// the same Transfer finds the folder its partial file is in.
    #[prost(bool, tag = "9")]
    pub drop_folder_new: bool,
}

/// What to do when a Transfer's destination already exists. Nothing is
/// ever overwritten without [`IfExists::Replace`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum IfExists {
    /// Refuse with [`ErrorCode::FileExists`].
    Refuse = 0,
    /// Replace it (the user decided to overwrite it).
    Replace = 1,
    /// Keep both: give the new file a free name (`name-1.ext`, ...).
    KeepBoth = 2,
}

/// The reply to [`PutFile`]: send the data from `offset`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PutReady {
    /// Bytes an interrupted attempt already delivered; the data starts
    /// here. 0 for a fresh upload.
    #[prost(uint64, tag = "1")]
    pub offset: u64,
    /// The absolute path the file will have (unless [`IfExists::KeepBoth`]
    /// has to pick another name).
    #[prost(bytes = "vec", tag = "2")]
    pub path: Vec<u8>,
}

/// The next piece of a file. At most [`MAX_FILE_DATA`] bytes.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileData {
    /// Where in the file the piece starts: exactly where the last ended.
    #[prost(uint64, tag = "1")]
    pub offset: u64,
    /// The bytes.
    #[prost(bytes = "vec", tag = "2")]
    pub data: Vec<u8>,
}

/// The most bytes one [`FileData`] carries.
pub const MAX_FILE_DATA: usize = 256 * 1024;

/// The receiver has written the file's bytes before `offset`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileAck {
    /// Bytes written so far.
    #[prost(uint64, tag = "1")]
    pub offset: u64,
}

/// The upload's data is all sent. The reply is a [`PutDone`], or
/// [`ErrorCode::DigestMismatch`] (the file is thrown away),
/// [`ErrorCode::FileExists`] (one appeared meanwhile; the data stays for a
/// retry with the same `transfer_id`).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PutEnd {
    /// The SHA-256 of the whole file (32 bytes).
    #[prost(bytes = "vec", tag = "1")]
    pub sha256: Vec<u8>,
}

/// The uploaded file is verified and in place.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PutDone {
    /// Its absolute path.
    #[prost(bytes = "vec", tag = "1")]
    pub path: Vec<u8>,
    /// Its size.
    #[prost(uint64, tag = "2")]
    pub size: u64,
}

/// Downloads a file from the Host. The reply is a [`GetReady`], then
/// [`FileData`] from `offset` and a [`GetEnd`]; or an [`Error`]:
/// [`ErrorCode::NoSuchFile`], [`ErrorCode::NotAFile`],
/// [`ErrorCode::PermissionDenied`], [`ErrorCode::FileChanged`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GetFile {
    /// The file: absolute, `~/...`, or relative to the home directory.
    #[prost(bytes = "vec", tag = "1")]
    pub path: Vec<u8>,
    /// Bytes the Client already has from an interrupted attempt; the data
    /// starts here.
    #[prost(uint64, tag = "2")]
    pub offset: u64,
    /// The most bytes sent and not yet acknowledged; 0 for the Host's
    /// default.
    #[prost(uint64, tag = "3")]
    pub window: u64,
    /// When resuming: the size the file had, from the first [`GetReady`].
    /// If it differs now, the reply is [`ErrorCode::FileChanged`].
    #[prost(uint64, tag = "4")]
    pub expect_size: u64,
    /// When resuming: the modification time the file had.
    #[prost(uint64, tag = "5")]
    pub expect_modified_ns: u64,
}

/// The reply to [`GetFile`]: the data follows.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GetReady {
    /// The file's absolute path.
    #[prost(bytes = "vec", tag = "1")]
    pub path: Vec<u8>,
    /// Its size: the data ends there.
    #[prost(uint64, tag = "2")]
    pub size: u64,
    /// Its modification time, in nanoseconds since the Unix epoch.
    #[prost(uint64, tag = "3")]
    pub modified_ns: u64,
}

/// The download's data is all sent.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GetEnd {
    /// The SHA-256 of the whole file as read (32 bytes).
    #[prost(bytes = "vec", tag = "1")]
    pub sha256: Vec<u8>,
}

/// Stops the Transfer the envelope's `request_id` started, and deletes the
/// partial file of an upload.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct CancelTransfer {}

/// The reply to [`CancelTransfer`]: nothing more of that Transfer follows.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct TransferCancelled {}

/// The Client's heartbeat on a bridge channel: a link that carries no
/// [`Pong`] back in time is dead. Answered on any channel that isn't a
/// terminal channel yet ([`crate::capability::PING`]).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Ping {}

/// The reply to [`Ping`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Pong {}

/// Asks a bridge to delete every installed Release that is older than its
/// own and that no Session uses any more: no Session record names it, on
/// any machine sharing the home directory, and no program runs from it on
/// this machine. Newer Releases are left alone; they belong to a newer
/// neno. Only a bridge run from an installed Release can do this (else
/// [`ErrorCode::Internal`]).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct RemoveUnusedReleases {}

/// The reply to [`RemoveUnusedReleases`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ReleasesRemoved {
    /// The Releases that were deleted, oldest first.
    #[prost(string, repeated, tag = "1")]
    pub release_ids: Vec<String>,
}

/// Moves a Session onto the bridge's own Release, which must be newer than
/// the one it runs on (ADR 0009): the programs running in it are ended, as
/// a shutdown would end them, and the Session is Recovered on the bridge's
/// Release, with its screen, scrollback, working directory and history.
/// Only ask once the user has confirmed: nothing that ran in it comes back.
/// An Interrupted Session is just Recovered there. Refused with
/// [`ErrorCode::NoSuchSession`], or [`ErrorCode::InvalidArgument`] when the
/// Session already runs on this Release or on a newer one
/// ([`crate::capability::MOVE`]).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MoveSession {
    /// The Session to Move.
    #[prost(string, tag = "1")]
    pub session_id: String,
    /// The Local Host's environment, for the Moved Session's new shell (see
    /// [`crate::environment`]); empty from any other Client, and
    /// ignored by any other bridge. At most
    /// [`crate::environment::MAX_ENVIRONMENT_LEN`] bytes. Never stored.
    #[prost(message, repeated, tag = "180")]
    pub environment: Vec<crate::environment::EnvVar>,
}

/// The reply to [`MoveSession`]: the Session runs on the bridge's Release
/// now, in a new generation.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionMoved {
    /// The Session as it is now.
    #[prost(message, optional, boxed, tag = "1")]
    pub session: Option<Box<SessionSummary>>,
}

/// Asks a bridge what may keep neno from working on its machine: what
/// `neno-server doctor` finds there (capability `doctor`). Used to explain
/// Sessions that didn't survive a logout.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Diagnose {}

/// The reply to [`Diagnose`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Diagnosis {
    /// Everything checked, in the doctor's order.
    #[prost(message, repeated, tag = "1")]
    pub findings: Vec<Finding>,
}

/// One thing `neno-server doctor` found. Never holds terminal contents.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Finding {
    /// Which check found it, such as `logout` (see `neno-server doctor`).
    #[prost(string, tag = "1")]
    pub check: String,
    /// How bad it is: a [`FindingSeverity`].
    #[prost(enumeration = "FindingSeverity", tag = "2")]
    pub severity: i32,
    /// One line saying what was found.
    #[prost(string, tag = "3")]
    pub summary: String,
    /// What it means for neno, and what to do about it.
    #[prost(string, tag = "4")]
    pub explanation: String,
}

/// How bad a [`Finding`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum FindingSeverity {
    /// Not given, or a severity this Release doesn't know.
    Unspecified = 0,
    /// Checked, and fine.
    Ok = 1,
    /// Something neno works around, or that may cause trouble.
    Warning = 2,
    /// Something that stops neno from working as it should.
    Error = 3,
}

/// The Session asks for the user's attention. A Client shows it on the
/// Session's Tab (unless the user is looking at it) and on the desktop.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct Alert {
    /// A short title, for a desktop notification.
    #[prost(string, tag = "1")]
    pub title: String,
    /// What happened, in a sentence or two.
    #[prost(string, tag = "2")]
    pub body: String,
    /// Set when one of the commands the Session was created with failed:
    /// the rest were not typed.
    #[prost(message, optional, tag = "3")]
    pub command_failed: Option<CommandFailed>,
    /// Set when a program rang the bell (BEL).
    #[prost(message, optional, tag = "4")]
    pub bell: Option<AlertBell>,
    /// Set when a program sent a desktop-notification sequence (OSC 9 or
    /// OSC 777 `notify`).
    #[prost(message, optional, tag = "5")]
    pub notification: Option<AlertNotification>,
}

/// The most bytes of an [`Alert`]'s title: longer ones are cut, at a
/// character boundary.
pub const MAX_ALERT_TITLE_LEN: usize = 256;

/// The most bytes of an [`Alert`]'s body.
pub const MAX_ALERT_BODY_LEN: usize = 1024;

/// A program rang the bell.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct AlertBell {}

/// A program sent a desktop-notification sequence. Its text, cut to
/// [`MAX_ALERT_TITLE_LEN`] and [`MAX_ALERT_BODY_LEN`] bytes, with control
/// characters turned into spaces.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct AlertNotification {
    /// Empty when the sequence has none (OSC 9).
    #[prost(string, tag = "1")]
    pub title: String,
    #[prost(string, tag = "2")]
    pub body: String,
}

/// A command the worker typed exited with a non-zero status.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct CommandFailed {
    /// The command, as it was typed.
    #[prost(string, tag = "1")]
    pub command: String,
    /// Its exit status, as the shell's prompt saw it (`$?`).
    #[prost(int32, tag = "2")]
    pub exit_status: i32,
}

/// Run commands in the Session again, as a Recipe's Tab created it with
/// ("Run Recipe commands again"). Checked like [`CreateSession::commands`].
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct RunCommands {
    /// The commands, in order. At least one.
    #[prost(string, repeated, tag = "1")]
    pub commands: Vec<String>,
    /// The sender's token of its grant of Control.
    #[prost(uint64, tag = "50")]
    pub control_token: u64,
}

/// The reply to [`RunCommands`]: the worker's runner has the commands.
#[derive(Clone, Copy, PartialEq, Eq, ::prost::Message)]
pub struct CommandsRunning {}

/// The directory a Session's shell works in, as its integration reported
/// it at a prompt.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct WorkingDirectory {
    /// The path's bytes, which need not be UTF-8. Absolute.
    #[prost(bytes = "vec", tag = "1")]
    pub cwd: Vec<u8>,
}

/// Ask the Client in Control to download files (`neno get`).
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct SendToClient {
    /// The files' absolute paths on the Host, at most [`MAX_SEND_PATHS`].
    #[prost(bytes = "vec", repeated, tag = "1")]
    pub paths: Vec<Vec<u8>>,
}

/// The reply to [`SendToClient`]: the files were asked for.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct SentToClient {
    /// The name of the computer whose Client downloads them.
    #[prost(string, tag = "1")]
    pub client_name: String,
}

/// Files a program in the Session asks the Client to download.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct DownloadRequest {
    /// The files' absolute paths on the Host.
    #[prost(bytes = "vec", repeated, tag = "1")]
    pub paths: Vec<Vec<u8>>,
}

/// The most files one [`SendToClient`] may ask for.
pub const MAX_SEND_PATHS: usize = 256;

/// What a mux is: the first frame it sends (see [`crate::mux`]).
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct MuxHello {
    /// The mux's own Release ID: the Release a channel runs when its
    /// [`MuxOpen`] names none.
    #[prost(string, tag = "1")]
    pub release_id: String,
    /// The mux protocol revision ([`crate::mux::MUX_REVISION`]).
    #[prost(uint32, tag = "2")]
    pub mux_revision: u32,
    /// Optional features of the mux.
    #[prost(string, repeated, tag = "3")]
    pub capabilities: Vec<String>,
    /// The install directory its Releases are in (such as
    /// `/home/me/.local/share/neno`), or empty if it can't tell.
    #[prost(string, tag = "4")]
    pub install_root: String,
    /// The Releases installed there, its own included, sorted.
    #[prost(string, repeated, tag = "5")]
    pub installed: Vec<String>,
}

/// Start a program of an installed Release on a new channel.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct MuxOpen {
    /// The channel's ID, chosen by the Client: nonzero, and never one that
    /// is still open.
    #[prost(uint32, tag = "1")]
    pub channel: u32,
    /// The Release whose `neno-server` runs; empty for the mux's own.
    #[prost(string, tag = "2")]
    pub release_id: String,
    /// What it runs.
    #[prost(enumeration = "MuxProgram", tag = "3")]
    pub program: i32,
    /// Its `--storage-quota`, in bytes.
    #[prost(uint64, tag = "4")]
    pub storage_quota: u64,
}

/// Which `neno-server` program a mux channel runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum MuxProgram {
    /// Not set: refused.
    Unspecified = 0,
    /// `bridge --stdio`.
    Bridge = 1,
    /// `transfer --stdio`.
    Transfer = 2,
}

/// Bytes on a channel.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct MuxData {
    /// The channel.
    #[prost(uint32, tag = "1")]
    pub channel: u32,
    /// The bytes, at most [`crate::mux::MAX_MUX_DATA`].
    #[prost(bytes = "vec", tag = "2")]
    pub data: Vec<u8>,
    /// From the mux: whether they came from the program's stderr rather
    /// than its stdout.
    #[prost(bool, tag = "3")]
    pub stderr: bool,
}

/// The channel's stdin ends, once what was sent before is written.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct MuxEof {
    /// The channel.
    #[prost(uint32, tag = "1")]
    pub channel: u32,
}

/// The Client is done with a channel: its stdin ends, and its output is
/// dropped. A [`MuxExit`] still follows.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct MuxClose {
    /// The channel.
    #[prost(uint32, tag = "1")]
    pub channel: u32,
}

/// How a channel's program ended. Its last [`MuxData`] came before this.
#[derive(Clone, PartialEq, Eq, ::prost::Message)]
pub struct MuxExit {
    /// The channel.
    #[prost(uint32, tag = "1")]
    pub channel: u32,
    /// Its exit status, if it exited.
    #[prost(uint32, optional, tag = "2")]
    pub exit_status: Option<u32>,
    /// The signal that ended it, without `SIG` (`KILL`), if one did.
    #[prost(string, tag = "3")]
    pub signal: String,
    /// Why the mux didn't start it, if it didn't.
    #[prost(string, tag = "4")]
    pub refused: String,
}
