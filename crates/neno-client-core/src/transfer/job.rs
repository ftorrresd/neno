//! The queue's runner: the transfer channel, and one Transfer at a time on
//! it.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use neno_proto::{
    Body, CancelTransfer, Envelope, FileAck, FileData, GetFile, MAX_FILE_DATA, PutEnd, PutFile,
    capability,
};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, Write};
use tokio::sync::watch;

use super::error::{TransferError, TransferErrorKind};
use super::local::{self, PlaceError};
use super::{
    Download, IfExists, Memo, RemoteDestination, Shared, TransferOptions, TransferState,
    TransferStatus, Upload, UploadSource, Work,
};
use crate::bridge::link::{Incoming, Link, Program};
use crate::bridge::{Launcher, client_hello};

/// How a Transfer's attempt ended.
enum Outcome {
    Finished(PathBuf),
    Failed(TransferError),
    Cancelled,
    /// The channel is gone or stuck; it is not used again.
    Interrupted(String),
}

/// A Transfer taken from the queue to run.
struct Run {
    id: super::TransferId,
    wire_id: String,
    work: Work,
    status: Arc<watch::Sender<TransferStatus>>,
    cancel: watch::Receiver<bool>,
    memo: Memo,
    restart: bool,
    /// Only delete the Host's partial file of this cancelled upload.
    discard: bool,
}

/// What the runner needs to know besides the Transfer.
struct Context<'a> {
    shared: &'a Shared,
    options: TransferOptions,
    shutdown: watch::Receiver<bool>,
}

impl Context<'_> {
    fn update(&self, run: &Run, change: impl FnOnce(&mut TransferStatus)) {
        run.status.send_modify(change);
        self.shared.activity();
    }
}

/// Runs the queue until its [`super::Transfers`] is dropped.
pub(super) async fn run_queue(shared: Arc<Shared>) {
    let mut shutdown = shared.shutdown.subscribe();
    let mut channel: Option<Channel> = None;
    loop {
        let notified = shared.wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if *shutdown.borrow() {
            break;
        }
        let Some((run, launcher, options)) = take_next(&shared, &mut channel) else {
            if let Some(mut idle) = channel.take() {
                idle.link.sender.close().await;
            }
            tokio::select! {
                () = &mut notified => continue,
                _ = shutdown.changed() => break,
            }
        };
        let context = Context {
            shared: &shared,
            options,
            shutdown: shutdown.clone(),
        };
        if channel.is_none() {
            match Channel::open(&launcher, &context.options).await {
                Ok(opened) => channel = Some(opened),
                Err(outcome) => {
                    settle(&shared, run, outcome);
                    continue;
                }
            }
        }
        let Some(open) = channel.as_mut() else {
            continue;
        };
        let mut run = run;
        let outcome = if run.discard {
            discard(open, &context, &run).await
        } else {
            match run.work.clone() {
                Work::Upload(upload) => upload_file(open, &context, &mut run, &upload).await,
                Work::Download(download) => {
                    download_file(open, &context, &mut run, &download).await
                }
            }
        };
        if matches!(outcome, Outcome::Interrupted(_)) {
            channel = None;
        }
        settle(&shared, run, outcome);
    }
    // Whatever didn't finish is Interrupted, keeping what it copied.
    let queue = shared.lock();
    for job in &queue.jobs {
        let state = job.status.borrow().state.clone();
        if !state.is_settled() {
            job.status.send_modify(|status| {
                status.state = match state {
                    TransferState::Cancelling => TransferState::Cancelled,
                    _ => TransferState::Interrupted {
                        reason: "the Transfer queue was closed".to_owned(),
                    },
                };
            });
        }
    }
    drop(queue);
    shared.activity();
}

/// Takes the next Transfer to run, marking it Running. Drops the channel
/// if the queue was given a new connection.
fn take_next(
    shared: &Shared,
    channel: &mut Option<Channel>,
) -> Option<(Run, Launcher, TransferOptions)> {
    let mut queue = shared.lock();
    if queue.relaunch {
        queue.relaunch = false;
        *channel = None;
    }
    // Cancelled uploads' partial files go first: their Transfers wait.
    let next = match queue.jobs.iter().position(|job| job.discard) {
        Some(index) => index,
        None => queue
            .jobs
            .iter()
            .position(|job| matches!(job.status.borrow().state, TransferState::Queued))?,
    };
    let job = &mut queue.jobs[next];
    let discard = job.discard;
    if !discard {
        job.status
            .send_modify(|status| status.state = TransferState::Running);
    }
    let run = Run {
        id: job.id,
        wire_id: job.wire_id.clone(),
        work: job.work.clone(),
        status: job.status.clone(),
        cancel: job.cancel.subscribe(),
        memo: job.memo.clone(),
        restart: std::mem::take(&mut job.restart),
        discard,
    };
    // A discard runs once, whatever happens.
    job.discard = false;
    let launcher = queue.launcher.clone();
    let options = queue.options.clone();
    drop(queue);
    shared.activity();
    Some((run, launcher, options))
}

/// Records how a run ended.
fn settle(shared: &Shared, run: Run, outcome: Outcome) {
    let mut queue = shared.lock();
    let Some(job) = queue.jobs.iter_mut().find(|job| job.id == run.id) else {
        return;
    };
    if run.discard {
        // Deleted, or the Host is out of reach: it deletes partial files
        // untouched for seven days itself.
        if matches!(outcome, Outcome::Cancelled) {
            job.memo.remote_partial = false;
        }
        job.status
            .send_modify(|status| status.state = TransferState::Cancelled);
        drop(queue);
        shared.wake.notify_one();
        shared.activity();
        return;
    }
    job.memo = run.memo;
    if let Outcome::Failed(error) = &outcome
        && error.kind() == TransferErrorKind::DigestMismatch
    {
        job.restart = true;
    }
    let state = match outcome {
        Outcome::Finished(path) => TransferState::Finished { path },
        Outcome::Failed(error) => TransferState::Failed(error),
        Outcome::Cancelled => TransferState::Cancelled,
        Outcome::Interrupted(reason) => TransferState::Interrupted { reason },
    };
    let state = if matches!(state, TransferState::Cancelled) && job.memo.remote_partial {
        job.discard = true;
        TransferState::Cancelling
    } else {
        state
    };
    job.status.send_modify(|status| status.state = state);
    drop(queue);
    shared.wake.notify_one();
    shared.activity();
}

/// The transfer channel: `neno-server transfer --stdio` on a channel of
/// its own.
struct Channel {
    link: Link,
    next_request: u64,
    timeout: Duration,
    /// The server puts Drops in folders ([`capability::DROP_FOLDERS`]).
    drop_folders: bool,
}

/// What came over the channel for the Transfer in progress.
enum Event {
    Message(Body),
    /// The channel is gone or stuck.
    Lost(String),
}

impl Channel {
    async fn open(launcher: &Launcher, options: &TransferOptions) -> Result<Channel, Outcome> {
        // A stuck SSH connection may never answer a channel request.
        let launched = tokio::time::timeout(
            options.request_timeout,
            launcher.launch_program(Program::Transfer, options.storage_quota, None),
        )
        .await
        .map_err(|_| {
            Outcome::Interrupted(format!(
                "the Host didn't open a transfer channel in {} s",
                options.request_timeout.as_secs()
            ))
        })?;
        let link = launched.map_err(|error| Outcome::Interrupted(error.to_string()))?;
        let mut channel = Channel {
            link,
            next_request: 1,
            timeout: options.request_timeout,
            drop_folders: false,
        };
        let request_id = channel
            .start(Body::Hello(client_hello()))
            .await
            .map_err(Outcome::Interrupted)?;
        match channel.reply(request_id).await {
            Event::Message(Body::Hello(hello)) => {
                if hello.capabilities.iter().any(|c| c == capability::TRANSFER) {
                    channel.drop_folders = hello
                        .capabilities
                        .iter()
                        .any(|c| c == capability::DROP_FOLDERS);
                    Ok(channel)
                } else {
                    Err(Outcome::Failed(TransferError::new(
                        TransferErrorKind::Unsupported,
                        format!(
                            "neno-server {} on the Host can't transfer files; Update it",
                            hello.release_id
                        ),
                    )))
                }
            }
            Event::Message(other) => Err(Outcome::Interrupted(format!(
                "the transfer channel answered hello with {}",
                crate::bridge::body_name(&other)
            ))),
            Event::Lost(reason) => Err(Outcome::Interrupted(reason)),
        }
    }

    /// Sends a request; returns its ID.
    async fn start(&mut self, body: Body) -> Result<u64, String> {
        let request_id = self.next_request;
        self.next_request += 1;
        self.send(request_id, body).await?;
        Ok(request_id)
    }

    async fn send(&mut self, request_id: u64, body: Body) -> Result<(), String> {
        self.link
            .sender
            .send(&Envelope::request(request_id, body))
            .await
            .map_err(|error| error.to_string())
    }

    /// The next message for `request_id`, waiting at most the timeout.
    async fn reply(&mut self, request_id: u64) -> Event {
        loop {
            match tokio::time::timeout(self.timeout, self.link.receiver.recv()).await {
                Err(_) => return self.stuck(),
                Ok(incoming) => {
                    if let Some(event) = filter(incoming, request_id) {
                        return event;
                    }
                }
            }
        }
    }

    /// The next message for `request_id` that has already arrived.
    fn try_reply(&mut self, request_id: u64) -> Option<Event> {
        while let Some(incoming) = self.link.receiver.try_recv() {
            if let Some(event) = filter(incoming, request_id) {
                return Some(event);
            }
        }
        None
    }

    fn stuck(&self) -> Event {
        Event::Lost(format!(
            "neno-server stopped answering for {} s",
            self.timeout.as_secs()
        ))
    }
}

/// Keeps what belongs to `request_id` (or ends the channel).
fn filter(incoming: Incoming, request_id: u64) -> Option<Event> {
    match incoming {
        Incoming::Frame(envelope) if envelope.request_id == request_id => {
            envelope.body.map(Event::Message)
        }
        Incoming::Frame(_) => None,
        Incoming::Ended(ending) => Some(Event::Lost(ending.error().to_string())),
    }
}

/// Runs `work` on `state` in tokio's blocking pool: hashing and disk I/O
/// never hold up the runtime, whose tasks also carry the Host's terminal
/// channels.
async fn off_runtime<S, R>(state: S, work: impl FnOnce(&mut S) -> R + Send + 'static) -> (S, R)
where
    S: Send + 'static,
    R: Send + 'static,
{
    let mut state = state;
    tokio::task::spawn_blocking(move || {
        let result = work(&mut state);
        (state, result)
    })
    .await
    .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()))
}

/// An upload's source, opened, and the SHA-256 of what was read from it.
struct Source {
    name: String,
    size: u64,
    modified: Option<SystemTime>,
    reader: SourceReader,
    hasher: Sha256,
}

enum SourceReader {
    File(std::fs::File, PathBuf),
    Bytes(Arc<[u8]>),
}

impl Source {
    fn open(source: &UploadSource) -> Result<Source, TransferError> {
        match source {
            UploadSource::File(path) => {
                let what = || format!("cannot read {}", path.display());
                let file =
                    std::fs::File::open(path).map_err(|e| TransferError::local(what(), &e))?;
                let meta = file
                    .metadata()
                    .map_err(|e| TransferError::local(what(), &e))?;
                if !meta.is_file() {
                    return Err(TransferError::new(
                        TransferErrorKind::NotAFile,
                        format!("{} is not a file", path.display()),
                    ));
                }
                Ok(Source {
                    name: path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    size: meta.len(),
                    modified: meta.modified().ok(),
                    reader: SourceReader::File(file, path.clone()),
                    hasher: Sha256::new(),
                })
            }
            UploadSource::Bytes { name, data } => Ok(Source {
                name: name.clone(),
                size: data.len() as u64,
                modified: None,
                reader: SourceReader::Bytes(data.clone()),
                hasher: Sha256::new(),
            }),
        }
    }

    /// Hashes the first `len` bytes (already on the Host) and moves past
    /// them. Blocking.
    fn skip(&mut self, len: u64) -> Result<(), TransferError> {
        match &mut self.reader {
            SourceReader::File(file, path) => {
                let read_error = |e: &std::io::Error| {
                    TransferError::local(format!("cannot read {}", path.display()), e)
                };
                self.hasher = local::hash_prefix(path, len).map_err(|e| read_error(&e))?;
                file.seek(std::io::SeekFrom::Start(len))
                    .map_err(|e| read_error(&e))?;
            }
            SourceReader::Bytes(data) => self.hasher.update(&data[..len as usize]),
        }
        Ok(())
    }

    /// Reads and hashes the `len` bytes at `offset` (the next ones).
    /// Blocking.
    fn read(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, TransferError> {
        let data = match &mut self.reader {
            SourceReader::File(file, path) => {
                let mut buf = vec![0u8; len];
                file.read_exact(&mut buf).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::UnexpectedEof {
                        TransferError::new(
                            TransferErrorKind::Changed,
                            format!("{} got shorter while it was copied", path.display()),
                        )
                    } else {
                        TransferError::local(format!("cannot read {}", path.display()), &error)
                    }
                })?;
                buf
            }
            SourceReader::Bytes(data) => data[offset as usize..offset as usize + len].to_vec(),
        };
        self.hasher.update(&data);
        Ok(data)
    }
}

/// Uploads, starting again from the beginning once if a resumed copy
/// turns out damaged.
async fn upload_file(
    channel: &mut Channel,
    context: &Context<'_>,
    run: &mut Run,
    upload: &Upload,
) -> Outcome {
    let mut restart = run.restart;
    loop {
        match upload_attempt(channel, context, run, upload, restart).await {
            Attempt::Again => restart = true,
            Attempt::Done(outcome) => return outcome,
        }
    }
}

enum Attempt {
    Done(Outcome),
    /// Start again from the beginning.
    Again,
}

async fn upload_attempt(
    channel: &mut Channel,
    context: &Context<'_>,
    run: &mut Run,
    upload: &Upload,
    restart: bool,
) -> Attempt {
    use Attempt::Done;
    let mut source = match Source::open(&upload.source) {
        Ok(source) => source,
        Err(error) => return Done(Outcome::Failed(error)),
    };
    // A source that changed since an interrupted attempt starts again.
    let facts = source.modified.map(|modified| (source.size, modified));
    let restart = restart || (run.memo.source.is_some() && run.memo.source != facts);
    run.memo.source = facts;
    let (path, drop_session_id, drop_folder, drop_folder_new) =
        match wire_destination(channel, &upload.destination) {
            Ok(destination) => destination,
            Err(error) => return Done(Outcome::Failed(error)),
        };
    let request = PutFile {
        transfer_id: run.wire_id.clone(),
        path,
        name: source.name.clone(),
        size: source.size,
        if_exists: wire_if_exists(upload.if_exists) as i32,
        drop_session_id,
        restart,
        drop_folder,
        drop_folder_new,
    };
    let request_id = match channel.start(Body::PutFile(request)).await {
        Ok(id) => id,
        Err(reason) => return Done(Outcome::Interrupted(reason)),
    };
    let offset = match channel.reply(request_id).await {
        Event::Message(Body::PutReady(ready)) => ready.offset,
        Event::Message(Body::Error(error)) => {
            return Done(Outcome::Failed(TransferError::refused(&error)));
        }
        Event::Message(other) => return Done(unexpected("PutReady", &other)),
        Event::Lost(reason) => return Done(Outcome::Interrupted(reason)),
    };
    run.memo.remote_partial = true;
    context.update(run, |status| {
        status.name = source.name.clone();
        status.size = Some(source.size);
        status.done = offset;
        status.resumed_from = offset;
    });
    let skipped;
    (source, skipped) = off_runtime(source, move |source| source.skip(offset)).await;
    if let Err(error) = skipped {
        return Done(cancel_after(channel, request_id, error).await);
    }
    let size = source.size;
    let window = context.options.window.max(MAX_FILE_DATA as u64);
    let mut sent = offset;
    let mut acked = offset;
    let mut ended = false;
    let mut cancel = run.cancel.clone();
    let mut shutdown = context.shutdown.clone();
    loop {
        // What arrived meanwhile: acknowledgements, the end, a refusal.
        let event = match channel.try_reply(request_id) {
            Some(event) => Some(event),
            None if *cancel.borrow() => {
                return Done(match cancel_on_host(channel, request_id).await {
                    // The Host deletes the partial file before it answers,
                    // and a finished upload has none.
                    Ok(Body::TransferCancelled(_) | Body::PutDone(_)) => {
                        run.memo.remote_partial = false;
                        Outcome::Cancelled
                    }
                    Ok(_) => Outcome::Cancelled,
                    Err(reason) => Outcome::Interrupted(reason),
                });
            }
            None if sent < size && sent - acked < window => {
                let len = (MAX_FILE_DATA as u64)
                    .min(size - sent)
                    .min(window - (sent - acked)) as usize;
                let read;
                (source, read) = off_runtime(source, move |source| source.read(sent, len)).await;
                let data = match read {
                    Ok(data) => data,
                    Err(error) => return Done(cancel_after(channel, request_id, error).await),
                };
                let piece = Body::FileData(FileData { offset: sent, data });
                if let Err(reason) = channel.send(request_id, piece).await {
                    return Done(Outcome::Interrupted(reason));
                }
                sent += len as u64;
                None
            }
            None if sent == size && !ended => {
                ended = true;
                let digest = std::mem::take(&mut source.hasher).finalize().to_vec();
                let end = Body::PutEnd(PutEnd { sha256: digest });
                if let Err(reason) = channel.send(request_id, end).await {
                    return Done(Outcome::Interrupted(reason));
                }
                None
            }
            None => tokio::select! {
                event = channel.reply(request_id) => Some(event),
                _ = cancel.changed() => None,
                _ = shutdown.changed() => {
                    return Done(Outcome::Interrupted("the Transfer queue was closed".to_owned()));
                }
            },
        };
        match event {
            None => {}
            Some(Event::Message(Body::FileAck(FileAck { offset }))) => {
                acked = offset.min(sent);
                context.update(run, |status| status.done = acked);
            }
            Some(Event::Message(Body::PutDone(done))) => {
                run.memo.remote_partial = false;
                context.update(run, |status| status.done = size);
                return Done(Outcome::Finished(PathBuf::from(
                    std::ffi::OsStr::from_bytes(&done.path),
                )));
            }
            Some(Event::Message(Body::Error(error))) => {
                let error = TransferError::refused(&error);
                if error.kind() == TransferErrorKind::DigestMismatch {
                    // The Host threw its copy away.
                    run.memo.remote_partial = false;
                    if offset > 0 && !restart {
                        return Attempt::Again;
                    }
                }
                return Done(Outcome::Failed(error));
            }
            Some(Event::Message(_)) => {}
            Some(Event::Lost(reason)) => return Done(Outcome::Interrupted(reason)),
        }
    }
}

/// Cancels the Transfer on the Host (deleting an upload's partial file)
/// and waits until nothing more of it comes.
async fn cancel_transfer(channel: &mut Channel, request_id: u64) -> Outcome {
    match cancel_on_host(channel, request_id).await {
        Ok(_) => Outcome::Cancelled,
        Err(reason) => Outcome::Interrupted(reason),
    }
}

/// Cancels the Transfer on the Host and waits until nothing more of it
/// comes. Returns the message that ended it: `TransferCancelled` once the
/// Host has deleted an upload's partial file, or the end or error that
/// crossed the cancel.
async fn cancel_on_host(channel: &mut Channel, request_id: u64) -> Result<Body, String> {
    let cancel = Body::CancelTransfer(CancelTransfer {});
    channel.send(request_id, cancel).await?;
    loop {
        match channel.reply(request_id).await {
            Event::Message(
                end @ (Body::TransferCancelled(_)
                | Body::PutDone(_)
                | Body::GetEnd(_)
                | Body::Error(_)),
            ) => return Ok(end),
            Event::Message(_) => {}
            Event::Lost(reason) => return Err(reason),
        }
    }
}

/// Fails with `error` after cancelling the Transfer on the Host.
async fn cancel_after(channel: &mut Channel, request_id: u64, error: TransferError) -> Outcome {
    match cancel_transfer(channel, request_id).await {
        Outcome::Interrupted(reason) => Outcome::Interrupted(reason),
        _ => Outcome::Failed(error),
    }
}

/// Deletes the partial file a cancelled upload left on the Host: opens
/// the upload again from nothing, and cancels it.
async fn discard(channel: &mut Channel, _context: &Context<'_>, run: &Run) -> Outcome {
    let Work::Upload(upload) = &run.work else {
        return Outcome::Cancelled;
    };
    let Ok((path, drop_session_id, drop_folder, drop_folder_new)) =
        wire_destination(channel, &upload.destination)
    else {
        return Outcome::Cancelled;
    };
    let name = match &upload.source {
        UploadSource::File(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        UploadSource::Bytes { name, .. } => name.clone(),
    };
    let request = PutFile {
        transfer_id: run.wire_id.clone(),
        path,
        name,
        size: 0,
        if_exists: neno_proto::IfExists::KeepBoth as i32,
        drop_session_id,
        restart: true,
        drop_folder,
        drop_folder_new,
    };
    let request_id = match channel.start(Body::PutFile(request)).await {
        Ok(id) => id,
        Err(reason) => return Outcome::Interrupted(reason),
    };
    match channel.reply(request_id).await {
        Event::Message(Body::PutReady(_)) => cancel_transfer(channel, request_id).await,
        Event::Message(_) => Outcome::Cancelled,
        Event::Lost(reason) => Outcome::Interrupted(reason),
    }
}

fn wire_if_exists(if_exists: IfExists) -> neno_proto::IfExists {
    match if_exists {
        IfExists::Refuse => neno_proto::IfExists::Refuse,
        IfExists::Replace => neno_proto::IfExists::Replace,
        IfExists::KeepBoth => neno_proto::IfExists::KeepBoth,
    }
}

fn unexpected(expected: &str, got: &Body) -> Outcome {
    Outcome::Interrupted(format!(
        "neno-server broke the protocol: expected {expected}, got {}",
        crate::bridge::body_name(got)
    ))
}

/// Where a download goes on this computer.
struct LocalTarget {
    dir: PathBuf,
    name: OsString,
}

impl LocalTarget {
    fn path(&self) -> PathBuf {
        self.dir.join(&self.name)
    }

    fn resolve(download: &Download) -> Result<LocalTarget, TransferError> {
        let remote_name = download.source.file_name().ok_or_else(|| {
            TransferError::new(
                TransferErrorKind::NotAFile,
                format!("{} names no file", download.source.display()),
            )
        })?;
        let destination = &download.destination;
        if destination.is_dir() {
            return Ok(LocalTarget {
                dir: destination.clone(),
                name: remote_name.to_owned(),
            });
        }
        let (Some(dir), Some(name)) = (destination.parent(), destination.file_name()) else {
            return Err(TransferError::new(
                TransferErrorKind::NotFound,
                format!("{} can't be a file's path", destination.display()),
            ));
        };
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        if !dir.is_dir() {
            return Err(TransferError::new(
                TransferErrorKind::NotFound,
                format!("there is no directory {}", dir.display()),
            ));
        }
        Ok(LocalTarget {
            dir: dir.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Refuses up front what `if_exists` wouldn't allow at the end.
    fn check(&self, if_exists: IfExists) -> Result<(), TransferError> {
        let path = self.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return Ok(());
        };
        match if_exists {
            IfExists::KeepBoth => Ok(()),
            IfExists::Refuse => Err(TransferError::new(
                TransferErrorKind::Exists,
                format!("{} already exists", path.display()),
            )),
            IfExists::Replace if meta.is_dir() => Err(TransferError::new(
                TransferErrorKind::NotAFile,
                format!("{} is a directory", path.display()),
            )),
            IfExists::Replace => Ok(()),
        }
    }
}

/// Downloads, starting again from the beginning once if the file changed
/// since an interrupted attempt or a resumed copy turns out damaged.
async fn download_file(
    channel: &mut Channel,
    context: &Context<'_>,
    run: &mut Run,
    download: &Download,
) -> Outcome {
    let mut restart = run.restart;
    loop {
        match download_attempt(channel, context, run, download, restart).await {
            Attempt::Again if !restart => restart = true,
            Attempt::Again => {
                return Outcome::Failed(TransferError::new(
                    TransferErrorKind::Changed,
                    format!(
                        "{} keeps changing while it is copied",
                        download.source.display()
                    ),
                ));
            }
            Attempt::Done(outcome) => return outcome,
        }
    }
}

async fn download_attempt(
    channel: &mut Channel,
    context: &Context<'_>,
    run: &mut Run,
    download: &Download,
    restart: bool,
) -> Attempt {
    use Attempt::Done;
    let target = match LocalTarget::resolve(download) {
        Ok(target) => target,
        Err(error) => return Done(Outcome::Failed(error)),
    };
    if let Err(error) = target.check(download.if_exists) {
        return Done(Outcome::Failed(error));
    }
    let partial_path = local::partial_path(&target.dir, &run.wire_id);
    let partial = match local::open_partial(&partial_path) {
        Ok(file) => file,
        Err(error) => {
            return Done(Outcome::Failed(TransferError::local(
                format!("cannot write in {}", target.dir.display()),
                &error,
            )));
        }
    };
    run.memo.local_partial = Some(partial_path.clone());
    let local_error = |error: std::io::Error| {
        Done(Outcome::Failed(TransferError::local(
            format!("cannot write {}", partial_path.display()),
            &error,
        )))
    };
    let mut offset = match partial.metadata() {
        Ok(meta) => meta.len(),
        Err(error) => return local_error(error),
    };
    let expected = run.memo.remote.filter(|_| !restart);
    if expected.is_none() || expected.is_some_and(|(size, _)| offset > size) {
        if let Err(error) = partial.set_len(0) {
            return local_error(error);
        }
        offset = 0;
    }
    let (expect_size, expect_modified_ns) = expected.unwrap_or_default();
    let request = GetFile {
        path: download.source.as_os_str().as_bytes().to_vec(),
        offset,
        window: context.options.window,
        expect_size,
        expect_modified_ns,
    };
    let request_id = match channel.start(Body::GetFile(request)).await {
        Ok(id) => id,
        Err(reason) => return Done(Outcome::Interrupted(reason)),
    };
    let size = match channel.reply(request_id).await {
        Event::Message(Body::GetReady(ready)) => {
            run.memo.remote = Some((ready.size, ready.modified_ns));
            ready.size
        }
        Event::Message(Body::Error(error)) => {
            let error = TransferError::refused(&error);
            if error.kind() == TransferErrorKind::Changed && offset > 0 {
                run.memo.remote = None;
                return Attempt::Again;
            }
            return Done(Outcome::Failed(error));
        }
        Event::Message(other) => return Done(unexpected("GetReady", &other)),
        Event::Lost(reason) => return Done(Outcome::Interrupted(reason)),
    };
    context.update(run, |status| {
        status.size = Some(size);
        status.done = offset;
        status.resumed_from = offset;
    });
    let path = partial_path.clone();
    let (mut sink, started) = off_runtime(
        Sink {
            file: partial,
            hasher: Sha256::new(),
        },
        move |sink| {
            sink.hasher = local::hash_prefix(&path, offset)?;
            sink.file.seek(std::io::SeekFrom::Start(offset)).map(drop)
        },
    )
    .await;
    if let Err(error) = started {
        return local_error(error);
    }
    let mut received = offset;
    let mut cancel = run.cancel.clone();
    let mut shutdown = context.shutdown.clone();
    loop {
        if *cancel.borrow() {
            let outcome = cancel_transfer(channel, request_id).await;
            if matches!(outcome, Outcome::Cancelled) {
                let _ = std::fs::remove_file(&partial_path);
                run.memo.local_partial = None;
            }
            return Done(outcome);
        }
        let event = tokio::select! {
            event = channel.reply(request_id) => event,
            _ = cancel.changed() => continue,
            _ = shutdown.changed() => {
                return Done(Outcome::Interrupted("the Transfer queue was closed".to_owned()));
            }
        };
        match event {
            Event::Message(Body::FileData(piece)) => {
                if piece.offset != received || received + piece.data.len() as u64 > size {
                    return Done(Outcome::Interrupted(format!(
                        "neno-server sent data for offset {} where {received} was expected",
                        piece.offset
                    )));
                }
                let len = piece.data.len() as u64;
                let written;
                (sink, written) = off_runtime(sink, move |sink| {
                    sink.hasher.update(&piece.data);
                    sink.file.write_all(&piece.data)
                })
                .await;
                if let Err(error) = written {
                    let outcome = cancel_after(
                        channel,
                        request_id,
                        TransferError::local(
                            format!("cannot write {}", target.path().display()),
                            &error,
                        ),
                    )
                    .await;
                    return Done(outcome);
                }
                received += len;
                let ack = Body::FileAck(FileAck { offset: received });
                if let Err(reason) = channel.send(request_id, ack).await {
                    return Done(Outcome::Interrupted(reason));
                }
                context.update(run, |status| status.done = received);
            }
            Event::Message(Body::GetEnd(end)) => {
                if received != size {
                    return Done(Outcome::Interrupted(format!(
                        "neno-server ended the download after {received} of {size} bytes"
                    )));
                }
                if std::mem::take(&mut sink.hasher).finalize().as_slice() != end.sha256 {
                    let _ = std::fs::remove_file(&partial_path);
                    run.memo.local_partial = None;
                    run.memo.remote = None;
                    if offset > 0 && !restart {
                        return Attempt::Again;
                    }
                    return Done(Outcome::Failed(TransferError::new(
                        TransferErrorKind::DigestMismatch,
                        format!(
                            "{} arrived damaged (its SHA-256 doesn't match) and was thrown away",
                            download.source.display()
                        ),
                    )));
                }
                return Done(
                    finish_download(sink.file, &partial_path, &target, download.if_exists, run)
                        .await,
                );
            }
            Event::Message(Body::Error(error)) => {
                let error = TransferError::refused(&error);
                if error.kind() == TransferErrorKind::Changed {
                    run.memo.remote = None;
                    return Attempt::Again;
                }
                return Done(Outcome::Failed(error));
            }
            Event::Message(_) => {}
            Event::Lost(reason) => return Done(Outcome::Interrupted(reason)),
        }
    }
}

/// Where a download's bytes go, and the SHA-256 of what was written.
struct Sink {
    file: std::fs::File,
    hasher: Sha256,
}

/// Syncs the verified download and puts it in place.
async fn finish_download(
    file: std::fs::File,
    partial_path: &Path,
    target: &LocalTarget,
    if_exists: IfExists,
    run: &mut Run,
) -> Outcome {
    let partial = partial_path.to_owned();
    let dir = target.dir.clone();
    let name = target.name.clone();
    let (_, placed) = off_runtime(file, move |file| {
        file.sync_all().map_err(PlaceError::Io)?;
        local::place(&partial, &dir, &name, if_exists)
    })
    .await;
    match placed {
        Ok(path) => {
            run.memo.local_partial = None;
            Outcome::Finished(path)
        }
        Err(PlaceError::Exists(path)) => Outcome::Failed(TransferError::new(
            TransferErrorKind::Exists,
            format!("{} already exists", path.display()),
        )),
        Err(PlaceError::IsDirectory(path)) => Outcome::Failed(TransferError::new(
            TransferErrorKind::NotAFile,
            format!("{} is a directory", path.display()),
        )),
        Err(PlaceError::Io(error)) => Outcome::Failed(TransferError::local(
            format!("cannot save {}", target.path().display()),
            &error,
        )),
    }
}

/// An upload's destination as `PutFile` carries it: the path, the Session
/// of a Drop and the folder in its Drops folder.
fn wire_destination(
    channel: &Channel,
    destination: &RemoteDestination,
) -> Result<(Vec<u8>, String, Vec<u8>, bool), TransferError> {
    Ok(match destination {
        RemoteDestination::Path(path) => (
            path.as_os_str().as_bytes().to_vec(),
            String::new(),
            Vec::new(),
            false,
        ),
        RemoteDestination::Drops { session_id } => {
            (Vec::new(), session_id.clone(), Vec::new(), false)
        }
        RemoteDestination::DropFolder {
            session_id,
            folder,
            new,
        } => {
            if !channel.drop_folders {
                return Err(TransferError::new(
                    TransferErrorKind::Unsupported,
                    "the neno-server on the Host can't Drop folders; Update it",
                ));
            }
            (
                Vec::new(),
                session_id.clone(),
                folder.as_os_str().as_bytes().to_vec(),
                *new,
            )
        }
    })
}
