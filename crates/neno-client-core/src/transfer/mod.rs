//! Transfers and Drops: files between the Client's computer and a Host,
//! through `neno-server transfer` on an SSH channel of their own (ADR 0004,
//! no SFTP).
//!
//! ```text
//! Transfers::new(bridge.launcher()) ──► upload(Upload) / download(Download) ──► Transfer
//!   the Host's queue, one file at a         queued, run one at a time          status, progress,
//!   time on its own channel                                                    cancel, settled()
//! ```
//!
//! - [`Transfers`] is one Host's Transfer queue. It runs one Transfer at a
//!   time, in the order they were queued, on a transfer channel that it
//!   opens when there is work and closes when the queue is empty. The
//!   channel is separate from the control and terminal channels, and the
//!   data in flight on it is bounded ([`TransferOptions::window`]), so a big
//!   Transfer never delays keystrokes much.
//! - Every file is checked by SHA-256 on arrival, written to a private
//!   partial file next to its destination, and renamed into place
//!   atomically with mode 0600. Nothing existing is ever overwritten
//!   unless the Transfer says [`IfExists::Replace`]; by default it fails
//!   with [`TransferErrorKind::Exists`] before any data moves, and the user
//!   decides ([`Transfers::retry`]).
//! - A Transfer whose channel closes is [`TransferState::Interrupted`]; its
//!   partial file stays. [`Transfers::retry`] (same connection) or
//!   [`Transfers::reconnect`] (a new one) resumes it from where it stopped.
//!   A source that changed meanwhile is copied again from the start.
//! - A Drop is an upload to [`RemoteDestination::Drops`]: the Session's
//!   private Drops folder in the Host's per-machine cache directory, which
//!   counts against the total storage quota.
//!
//! Progress: each [`Transfer`] handle watches its [`TransferStatus`]; a
//! GUI sets [`TransferOptions::on_activity`] and reads [`Transfers::list`].
//! Everything here needs a tokio runtime with the time and I/O drivers.

mod error;
mod job;
mod local;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::{Notify, watch};

pub use error::{TransferError, TransferErrorKind};

use crate::bridge::{ActivityHandler, DEFAULT_STORAGE_QUOTA, Launcher};

/// Bytes of a Transfer in flight, sent and not yet written at the other
/// end, unless [`TransferOptions::window`] says otherwise: 1 MiB. Keystrokes
/// on the same SSH connection wait behind at most this much.
pub const DEFAULT_WINDOW: u64 = 512 * 1024;

/// How a Host's Transfer queue works.
#[derive(Clone)]
pub struct TransferOptions {
    /// The total storage quota on the Host, which Drops count against.
    /// Default: [`DEFAULT_STORAGE_QUOTA`], as for the bridge.
    pub storage_quota: u64,
    /// The most bytes in flight. Smaller keeps keystrokes quicker during a
    /// Transfer; larger copies faster over links with a long round trip
    /// (throughput is at most `window` per round trip). Default:
    /// [`DEFAULT_WINDOW`].
    pub window: u64,
    /// How long `neno-server` may take to answer or to make progress
    /// before the Transfer counts as interrupted. Default: 60 s.
    pub request_timeout: Duration,
    /// Called (from a background task) whenever a Transfer's status
    /// changes: a GUI wakes its event loop here and reads
    /// [`Transfers::list`].
    pub on_activity: Option<ActivityHandler>,
}

impl Default for TransferOptions {
    fn default() -> TransferOptions {
        TransferOptions {
            storage_quota: DEFAULT_STORAGE_QUOTA,
            window: DEFAULT_WINDOW,
            request_timeout: Duration::from_secs(60),
            on_activity: None,
        }
    }
}

impl std::fmt::Debug for TransferOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransferOptions")
            .field("storage_quota", &self.storage_quota)
            .field("window", &self.window)
            .field("request_timeout", &self.request_timeout)
            .field("on_activity", &self.on_activity.is_some())
            .finish()
    }
}

/// Identifies a Transfer within its queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransferId(u64);

/// Which way a Transfer goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// From the Client's computer to the Host.
    Upload,
    /// From the Host to the Client's computer.
    Download,
}

/// What to do when a Transfer's destination exists. Nothing is ever
/// overwritten without [`IfExists::Replace`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IfExists {
    /// Fail with [`TransferErrorKind::Exists`] (before copying anything,
    /// if the destination is there already), so the user can decide.
    #[default]
    Refuse,
    /// Replace it: the user decided to overwrite it.
    Replace,
    /// Keep both: the new file gets a free name (`name-1.ext`, …).
    KeepBoth,
}

/// What to upload.
#[derive(Clone, Debug)]
pub enum UploadSource {
    /// A file on this computer; the copy keeps its name.
    File(PathBuf),
    /// Bytes in memory (a clipboard image, say), under `name`.
    Bytes {
        /// The file name on the Host.
        name: String,
        /// The contents.
        data: Arc<[u8]>,
    },
}

/// Where an upload goes on the Host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteDestination {
    /// A path on the Host: an existing directory (the file keeps its name
    /// inside it) or the file's own path in an existing directory.
    /// Absolute, `~/…`, or relative to the home directory.
    Path(PathBuf),
    /// The Drops folder of a Session (a Drop).
    Drops {
        /// The Session's ID.
        session_id: String,
    },
    /// A folder inside a Session's Drops folder, created if missing: a
    /// folder Dropped whole keeps its layout. Needs a `neno-server` that
    /// announces [`neno_proto::capability::DROP_FOLDERS`] (else the
    /// Transfer fails with [`TransferErrorKind::Unsupported`]).
    DropFolder {
        /// The Session's ID.
        session_id: String,
        /// Relative: ordinary names joined by `/`.
        folder: PathBuf,
        /// Make the folder's first part anew, never into an existing one:
        /// a taken name gets the next free one (`project-1`, …), and
        /// [`TransferState::Finished`] says where it went. The rest of a
        /// folder Dropped whole then goes into that one, without `new`.
        new: bool,
    },
}

/// An upload to queue.
#[derive(Clone, Debug)]
pub struct Upload {
    /// What to copy.
    pub source: UploadSource,
    /// Where it goes.
    pub destination: RemoteDestination,
    /// What to do if the destination exists.
    pub if_exists: IfExists,
}

/// A download to queue.
#[derive(Clone, Debug)]
pub struct Download {
    /// The file on the Host: absolute, `~/…`, or relative to the home
    /// directory.
    pub source: PathBuf,
    /// Where it goes on this computer: an existing directory (the file
    /// keeps its name inside it) or the file's own path in an existing
    /// directory.
    pub destination: PathBuf,
    /// What to do if the destination exists.
    pub if_exists: IfExists,
}

/// Where a Transfer is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferState {
    /// Waiting for the Transfers before it.
    Queued,
    /// Copying.
    Running,
    /// Its channel closed (or the Host stopped answering). What arrived is
    /// kept; [`Transfers::retry`] or [`Transfers::reconnect`] resumes it.
    Interrupted {
        /// What is known about why.
        reason: String,
    },
    /// Done, verified and in place.
    Finished {
        /// Where the file is: on the Host for an upload (a Drop's path to
        /// type), on this computer for a download.
        path: PathBuf,
    },
    /// It failed; see the error.
    Failed(TransferError),
    /// Cancelled; the queue is deleting the partial file an earlier
    /// attempt left on the Host, and then it is
    /// [`TransferState::Cancelled`].
    Cancelling,
    /// Cancelled; its partial files are deleted. Only when the Host could
    /// not be reached may one stay there, until the Host deletes partial
    /// files untouched for seven days.
    Cancelled,
}

impl TransferState {
    /// Whether nothing more happens to it unless asked: every state but
    /// [`TransferState::Queued`], [`TransferState::Running`] and
    /// [`TransferState::Cancelling`].
    pub fn is_settled(&self) -> bool {
        !matches!(
            self,
            TransferState::Queued | TransferState::Running | TransferState::Cancelling
        )
    }
}

/// A Transfer as its progress view shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferStatus {
    /// Which Transfer.
    pub id: TransferId,
    /// Which way it goes.
    pub direction: Direction,
    /// The file's name.
    pub name: String,
    /// Its size, once known.
    pub size: Option<u64>,
    /// Bytes safely written at the destination so far.
    pub done: u64,
    /// Bytes that were already there when the current attempt started
    /// (resumed from an interrupted one).
    pub resumed_from: u64,
    /// Where it is.
    pub state: TransferState,
}

/// One Host's Transfer queue. See the [module docs](self).
pub struct Transfers {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Transfers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transfers").finish_non_exhaustive()
    }
}

/// A handle on one queued Transfer.
#[derive(Clone)]
pub struct Transfer {
    id: TransferId,
    status: watch::Receiver<TransferStatus>,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Transfer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transfer")
            .field("status", &*self.status.borrow())
            .finish_non_exhaustive()
    }
}

/// What the queue and its runner share.
struct Shared {
    queue: Mutex<Queue>,
    /// Woken when there is something new to run.
    wake: Notify,
    /// Set when the [`Transfers`] is dropped.
    shutdown: watch::Sender<bool>,
    on_activity: Option<ActivityHandler>,
}

struct Queue {
    launcher: Launcher,
    /// The current channel belongs to an older connection: open a new one.
    relaunch: bool,
    options: TransferOptions,
    next_id: u64,
    jobs: Vec<Job>,
}

/// What to transfer.
#[derive(Clone, Debug)]
enum Work {
    Upload(Upload),
    Download(Download),
}

/// What an earlier attempt learned, for resuming.
#[derive(Clone, Debug, Default)]
struct Memo {
    /// Upload: the local file's size and modification time.
    source: Option<(u64, std::time::SystemTime)>,
    /// Upload: the Host may hold a partial file of it.
    remote_partial: bool,
    /// Download: the Host's file's size and modification time.
    remote: Option<(u64, u64)>,
    /// Download: the partial file on this computer.
    local_partial: Option<PathBuf>,
}

struct Job {
    id: TransferId,
    /// Names the partial files; the same on every attempt.
    wire_id: String,
    work: Work,
    status: Arc<watch::Sender<TransferStatus>>,
    cancel: Arc<watch::Sender<bool>>,
    memo: Memo,
    /// The next attempt starts from the beginning.
    restart: bool,
    /// Cancelled after an upload left a partial file on the Host: the
    /// runner deletes it there.
    discard: bool,
}

impl Transfers {
    /// A Transfer queue for the Host `launcher` reaches
    /// ([`crate::bridge::Bridge::launcher`]). Check that the Host's
    /// `neno-server` offers `neno_proto::capability::TRANSFER`
    /// ([`crate::bridge::ServerInfo::has`]) first: an older one can't run
    /// Transfers, and they end up Interrupted.
    pub fn new(launcher: Launcher, options: TransferOptions) -> Transfers {
        let shared = Arc::new(Shared {
            on_activity: options.on_activity.clone(),
            queue: Mutex::new(Queue {
                launcher,
                relaunch: false,
                options,
                next_id: 1,
                jobs: Vec::new(),
            }),
            wake: Notify::new(),
            shutdown: watch::channel(false).0,
        });
        tokio::spawn(job::run_queue(shared.clone()));
        Transfers { shared }
    }

    /// Queues an upload.
    pub fn upload(&self, upload: Upload) -> Transfer {
        let name = match &upload.source {
            UploadSource::File(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            UploadSource::Bytes { name, .. } => name.clone(),
        };
        self.queue(Direction::Upload, name, Work::Upload(upload))
    }

    /// Queues a download.
    pub fn download(&self, download: Download) -> Transfer {
        let name = download
            .source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.queue(Direction::Download, name, Work::Download(download))
    }

    fn queue(&self, direction: Direction, name: String, work: Work) -> Transfer {
        let (id, status) = {
            let mut queue = self.shared.lock();
            let id = TransferId(queue.next_id);
            queue.next_id += 1;
            let status = Arc::new(
                watch::channel(TransferStatus {
                    id,
                    direction,
                    name,
                    size: None,
                    done: 0,
                    resumed_from: 0,
                    state: TransferState::Queued,
                })
                .0,
            );
            queue.jobs.push(Job {
                id,
                wire_id: wire_id(),
                work,
                status: status.clone(),
                cancel: Arc::new(watch::channel(false).0),
                memo: Memo::default(),
                restart: false,
                discard: false,
            });
            (id, status)
        };
        self.shared.wake.notify_one();
        self.shared.activity();
        Transfer {
            id,
            status: status.subscribe(),
            shared: self.shared.clone(),
        }
    }

    /// Every Transfer of this queue that hasn't been forgotten, in the
    /// order they were queued.
    pub fn list(&self) -> Vec<TransferStatus> {
        self.shared
            .lock()
            .jobs
            .iter()
            .map(|job| job.status.borrow().clone())
            .collect()
    }

    /// Cancels a Transfer: a queued one never starts, a running one stops,
    /// and its partial files are deleted. It is
    /// [`TransferState::Cancelled`] once they are: an upload that left a
    /// partial file on the Host is [`TransferState::Cancelling`] until the
    /// queue has deleted it there, which waits on the Host no longer than
    /// [`TransferOptions::request_timeout`] at a time. Finished Transfers
    /// stay finished.
    pub fn cancel(&self, id: TransferId) {
        self.shared.cancel(id);
    }

    /// Queues an Interrupted or Failed Transfer again, resuming from what
    /// it copied before. `if_exists`, when given, is the user's decision
    /// about an existing destination. Returns whether it was queued.
    pub fn retry(&self, id: TransferId, if_exists: Option<IfExists>) -> bool {
        let queued = {
            let mut queue = self.shared.lock();
            let Some(job) = queue.jobs.iter_mut().find(|job| job.id == id) else {
                return false;
            };
            let state = job.status.borrow().state.clone();
            match state {
                TransferState::Interrupted { .. } | TransferState::Failed(_) => {
                    if let Some(if_exists) = if_exists {
                        match &mut job.work {
                            Work::Upload(upload) => upload.if_exists = if_exists,
                            Work::Download(download) => download.if_exists = if_exists,
                        }
                    }
                    job.cancel.send_replace(false);
                    job.status
                        .send_modify(|status| status.state = TransferState::Queued);
                    true
                }
                _ => false,
            }
        };
        if queued {
            self.shared.wake.notify_one();
            self.shared.activity();
        }
        queued
    }

    /// Uses a new connection to the Host (after a reconnect) and resumes
    /// every Interrupted Transfer on it.
    pub fn reconnect(&self, launcher: Launcher) {
        {
            let mut queue = self.shared.lock();
            queue.launcher = launcher;
            queue.relaunch = true;
            for job in &queue.jobs {
                if matches!(job.status.borrow().state, TransferState::Interrupted { .. }) {
                    job.status
                        .send_modify(|status| status.state = TransferState::Queued);
                }
            }
        }
        self.shared.wake.notify_one();
        self.shared.activity();
    }

    /// Removes a settled Transfer from [`Transfers::list`].
    pub fn forget(&self, id: TransferId) {
        self.shared
            .lock()
            .jobs
            .retain(|job| job.id != id || !job.status.borrow().state.is_settled() || job.discard);
    }
}

impl Drop for Transfers {
    /// Stops the queue: a running Transfer is Interrupted, keeping what it
    /// copied.
    fn drop(&mut self) {
        self.shared.shutdown.send_replace(true);
    }
}

impl Transfer {
    /// Which Transfer this is.
    pub fn id(&self) -> TransferId {
        self.id
    }

    /// Where it is now.
    pub fn status(&self) -> TransferStatus {
        self.status.borrow().clone()
    }

    /// Waits for its status to change, and returns the new one.
    pub async fn changed(&mut self) -> TransferStatus {
        let _ = self.status.changed().await;
        self.status.borrow_and_update().clone()
    }

    /// Waits until it is settled ([`TransferState::is_settled`]): finished,
    /// failed, cancelled or interrupted.
    pub async fn settled(&mut self) -> TransferStatus {
        if let Ok(status) = self
            .status
            .wait_for(|status| status.state.is_settled())
            .await
        {
            return status.clone();
        }
        self.status.borrow().clone()
    }

    /// Cancels it (see [`Transfers::cancel`]).
    pub fn cancel(&self) {
        self.shared.cancel(self.id);
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn activity(&self) {
        if let Some(on_activity) = &self.on_activity {
            on_activity();
        }
    }

    fn cancel(&self, id: TransferId) {
        let mut local_partial = None;
        {
            let mut queue = self.lock();
            let Some(job) = queue.jobs.iter_mut().find(|job| job.id == id) else {
                return;
            };
            let state = job.status.borrow().state.clone();
            match state {
                TransferState::Running => {
                    job.cancel.send_replace(true);
                }
                TransferState::Queued
                | TransferState::Interrupted { .. }
                | TransferState::Failed(_) => {
                    local_partial = job.memo.local_partial.take();
                    let state = if job.memo.remote_partial {
                        job.discard = true;
                        TransferState::Cancelling
                    } else {
                        TransferState::Cancelled
                    };
                    job.status.send_modify(|status| status.state = state);
                }
                TransferState::Finished { .. }
                | TransferState::Cancelling
                | TransferState::Cancelled => return,
            }
        }
        if let Some(path) = local_partial {
            let _ = std::fs::remove_file(path);
        }
        self.wake.notify_one();
        self.activity();
    }
}

/// A fresh random ID for a Transfer's partial files.
fn wire_id() -> String {
    let mut bytes = [0u8; 16];
    rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty())
        .expect("the kernel's random numbers");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
