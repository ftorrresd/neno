//! The capabilities a bridge announces in its `Hello`. A Client turns on
//! what the server it talks to offers (ADR 0009); a later Release adds
//! names here and never changes what one means.

/// The control channel lists, creates, renames and terminates Sessions
/// (`ListSessions`, `CreateSession`, and `RenameSession` and `Terminate`
/// with a `session_id`).
pub const SESSIONS: &str = "sessions";

/// A channel whose first request is `Attach` carries that Session's
/// stream.
pub const ATTACH: &str = "attach";

/// Attaching an Interrupted Session Recovers it.
pub const RECOVER: &str = "recover";

/// `GetStorage`, and `CreateSession` refused while the total storage quota
/// is used up.
pub const STORAGE: &str = "storage";

/// `Ping` is answered with `Pong` on a channel that isn't a terminal
/// channel: the Client's heartbeat.
pub const PING: &str = "ping";

/// `RemoveUnusedReleases`, and attaching refused with `OtherRelease` for a
/// running Session of another Release (ADR 0009).
pub const RELEASES: &str = "releases";

/// `neno-server transfer --stdio` moves files between the Client and the
/// Host (uploads, downloads and Drops; see "Transfers" in the messages'
/// docs). A bridge announces it so a Client knows the command exists; the
/// transfer channel announces it in its own `Hello`.
pub const TRANSFER: &str = "transfer";

/// `Diagnose`: what `neno-server doctor` finds on the bridge's machine;
/// and Session listings say what Interrupted each Interrupted Session
/// (`SessionSummary.interruption`).
pub const DOCTOR: &str = "doctor";

/// `MoveSession`: a Session of an older Release is Moved onto the
/// bridge's (ADR 0009).
pub const MOVE: &str = "move";

/// A Drop may name a folder inside its Session's Drops folder
/// (`PutFile.drop_folder`), so a folder can be Dropped whole. A bridge and
/// a transfer channel announce it.
pub const DROP_FOLDERS: &str = "drop-folders";
/// Said by an attacher (a Client attaching a Session): it takes
/// `DownloadRequest` events, so `neno get` may ask it to download files.
pub const DOWNLOAD_REQUESTS: &str = "download-requests";

/// Everything an attacher of this Release takes.
pub const ATTACHER: &[&str] = &[DOWNLOAD_REQUESTS];

/// Everything a bridge of this Release offers.
pub const BRIDGE: &[&str] = &[
    SESSIONS,
    ATTACH,
    RECOVER,
    STORAGE,
    PING,
    RELEASES,
    TRANSFER,
    DOCTOR,
    MOVE,
    DROP_FOLDERS,
];

/// Everything a transfer channel of this Release offers.
pub const TRANSFER_CHANNEL: &[&str] = &[TRANSFER, DROP_FOLDERS];
