//! Transfers in the window: files copied on request between
//! this computer and the Host, in either direction, with their progress
//! shown and a way to cancel.
//!
//! - **Shift+drop** copies files into the directory the Tab's shell works
//!   in, as its shell integration reported it at the last prompt
//!   (`files_shift_dropped`); a plain drop makes Drops instead
//!   (`drops.rs`).
//! - **`neno get FILE`** inside a Session downloads the file into this
//!   computer's Downloads folder (the Session's worker passes the request
//!   to the window in Control).
//! - **Upload…** and **Download…** in the command palette ask for the
//!   path on the Host in a value step (relative to the shell's directory);
//!   Upload… then asks for the file on this computer.
//! - The **progress view** is a toast per Transfer, bottom right: what it
//!   copies, how far it got, and Cancel. A Transfer interrupted by a lost
//!   link shows Retry and resumes from where it stopped (also by itself
//!   when the window reconnects: [`Window::resume_transfers`]). More
//!   than [`Toasts::VISIBLE`] Transfers collapse into one toast for the
//!   rest, which can cancel them all.
//! - **Nothing is overwritten silently**: a Transfer whose destination
//!   exists stops before copying anything and the window asks whether to
//!   replace it, keep both, or not copy it.
//!
//! Each Transfer goes to or from the Host of the Tab it was asked in. It
//! shares that Host's Transfer queue in the window with Drops
//! ([`super::drops::DropQueue`], kept in the Host's
//! [`super::WindowHost`]), made at the first of either on the client
//! core; it runs one at a time on a channel of its own, and moves to the
//! new link when the Connection reconnects, resuming what was
//! Interrupted. A Transfer shown keeps its queue, so its toast works
//! after the Host's last Tab closed.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use neno_client_core::transfer::{
    Direction, Download, IfExists, RemoteDestination, Transfer, TransferErrorKind, TransferId,
    TransferState, TransferStatus, Upload, UploadSource,
};
use neno_render::ui::{Banner, BannerKind, Dialog, DialogButton, TitleBarHit, Toast, Toasts};

use std::sync::Arc;

use super::super::core::{HostLink, Message};
use super::super::host_connection::HostName;
use super::super::surface::Surface;
use super::terminate::WindowDialog;
use super::{DropQueue, Window};

/// Toasts of Transfers are numbered from here (one per Transfer shown).
const FIRST_TOAST: u64 = 1_000_000;
/// The toast standing for the Transfers that don't fit.
const MORE_TOAST: u64 = FIRST_TOAST - 1;

/// Toast buttons.
const CANCEL: &str = "cancel";
const RETRY: &str = "retry";
const CANCEL_ALL: &str = "cancel-all";

/// The overwrite question's buttons.
const REPLACE: &str = "replace";
const KEEP_BOTH: &str = "keep-both";
const SKIP: &str = "skip";

/// How long a finished Transfer's toast stays.
const FINISHED_TOAST: Duration = Duration::from_secs(8);
/// How often a running Transfer's progress is redrawn at most.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// What to copy.
#[derive(Clone, Debug)]
pub(crate) enum Work {
    Upload(Upload),
    Download(Download),
}

/// A Transfer queued, and how the window shows it.
pub(crate) struct Queued {
    pub transfer: Transfer,
    /// Where it goes, for the user: a directory on the Host or here.
    pub to: String,
    /// The Host it goes to or comes from, as the user sees it.
    pub host: String,
    /// The queue it is on.
    pub queue: DropQueue,
}

impl std::fmt::Debug for Queued {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Queued")
            .field("transfer", &self.transfer)
            .field("to", &self.to)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// One Transfer the window shows.
struct Shown {
    transfer: Transfer,
    /// Its toast's id.
    toast: u64,
    /// Where it goes, for the user.
    to: String,
    /// Its Host, for the user.
    host: String,
    /// The queue it is on.
    queue: DropQueue,
    /// When it finished (its toast goes a while later).
    finished: Option<Instant>,
    /// Its overwrite question was asked, or is waiting to be.
    asked: bool,
}

/// The window's Transfers.
pub(super) struct TransferView {
    shown: Vec<Shown>,
    next_toast: u64,
    /// Transfers whose destination exists, waiting for their question.
    pub(super) asking: VecDeque<TransferId>,
    /// Upload…'s Host and path there, between its two steps.
    pub upload_to: Option<(HostName, String)>,
    /// Where downloads go.
    downloads: Option<PathBuf>,
    /// When progress was last drawn.
    progress_drawn: Option<Instant>,
}

impl TransferView {
    pub fn new(downloads: Option<PathBuf>) -> TransferView {
        TransferView {
            shown: Vec::new(),
            next_toast: FIRST_TOAST,
            asking: VecDeque::new(),
            upload_to: None,
            downloads,
            progress_drawn: None,
        }
    }
}

impl Window {
    /// The link to the Host called `host` and the window's Transfer queue
    /// for it, while the Window shows the Host and it is reached.
    pub(super) fn transfer_queue(&self, host: &HostName) -> Option<(Arc<HostLink>, DropQueue)> {
        let entry = self.shown_host(host)?;
        Some((entry.connection.link()?, entry.queue.clone()))
    }

    /// The Host called `host` as the user sees it.
    pub(super) fn host_display_name(&self, host: &HostName) -> String {
        self.shown_host(host)
            .map_or_else(|| host.to_string(), |h| h.connection.display_name())
    }

    /// The Host of Tab `tab`.
    fn tab_host(&self, tab: Option<u64>) -> Option<HostName> {
        let tab = self.tabs.iter().find(|t| Some(t.id) == tab)?;
        Some(tab.connection().name().clone())
    }

    /// What Shift+drop does: files let go over the window at `(x, y)` are
    /// copied into the directory the shell of the Tab under the pointer
    /// (else the one shown) works in, as its shell integration reported it.
    /// Folders aren't copied this way (a plain drop Drops them whole).
    pub(super) fn files_shift_dropped(
        &mut self,
        x: f64,
        y: f64,
        paths: Vec<PathBuf>,
        surface: &mut dyn Surface,
    ) {
        let tab = match self.view.ui_mut().layout().title_bar.hit(x, y) {
            Some(TitleBarHit::Tab(id) | TitleBarHit::TabClose(id)) => Some(id),
            _ => self.active,
        };
        let cwd = tab
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .and_then(|tab| tab.session())
            .map(|session| session.cwd().map(Path::to_owned));
        let directory = match cwd {
            None => {
                self.transfer_banner(
                    "Nothing was copied: the Tab has no Session attached".to_owned(),
                    surface,
                );
                return;
            }
            Some(None) => {
                self.transfer_banner(
                    "Nothing was copied: the Session's shell hasn't said which directory it \
                     is in (a shell without neno's integration never does). Drop without \
                     Shift, or use Upload… in the command palette"
                        .to_owned(),
                    surface,
                );
                return;
            }
            Some(Some(cwd)) => cwd,
        };
        let Some(host) = self.tab_host(tab) else {
            return;
        };
        let mut works = Vec::new();
        for path in paths {
            if !path.is_file() {
                let why = if path.is_dir() {
                    "Shift+drop copies files, not folders; drop it without Shift to Drop it whole"
                } else {
                    "it isn't a file"
                };
                self.transfer_banner(
                    format!("{} wasn't copied: {why}", display_name(&path)),
                    surface,
                );
                continue;
            }
            works.push(Work::Upload(Upload {
                source: UploadSource::File(path),
                destination: RemoteDestination::Path(directory.clone()),
                if_exists: IfExists::Refuse,
            }));
        }
        self.start_transfers(&host, works);
    }

    /// Resumes every interrupted Transfer to or from the Host called
    /// `host` over a fresh transfer channel: what the window does once
    /// the Host is connected again.
    pub(super) fn resume_transfers(&mut self, host: &HostName) {
        let Some((link, queue)) = self.transfer_queue(host) else {
            return;
        };
        if queue.made().is_none() {
            return;
        }
        let wake = self.inbox.wake();
        self.core.runtime.spawn(async move {
            // On a new link the queue moves there, resuming everything.
            if let Ok((transfers, _)) = queue.get(&link, wake.clone()).await {
                for status in transfers.list() {
                    if matches!(status.state, TransferState::Interrupted { .. }) {
                        transfers.retry(status.id, None);
                    }
                }
            }
            wake();
        });
    }

    /// Downloads `paths` (absolute, on Tab `tab`'s Host) into the
    /// Downloads folder: `neno get` in that Tab.
    pub(super) fn download_requested(
        &mut self,
        tab: u64,
        paths: Vec<PathBuf>,
        surface: &mut dyn Surface,
    ) {
        let Some(host) = self.tab_host(Some(tab)) else {
            return;
        };
        let downloads = match self.downloads_dir() {
            Ok(dir) => dir,
            Err(error) => {
                self.transfer_banner(format!("Nothing was downloaded: {error}"), surface);
                return;
            }
        };
        let works = paths
            .into_iter()
            .map(|source| {
                Work::Download(Download {
                    source,
                    destination: downloads.clone(),
                    if_exists: IfExists::Refuse,
                })
            })
            .collect();
        self.start_transfers(&host, works);
    }

    /// Download…'s value: `path` on the Host, relative to the active Tab's
    /// shell's directory.
    pub(super) fn download_from_palette(&mut self, path: &str) -> Result<(), String> {
        let path = path.trim();
        if path.is_empty() {
            return Err("Type the path of a file on the Host".to_owned());
        }
        let downloads = self.downloads_dir()?;
        let source = self.remote_path(path);
        let host = self.current().name().clone();
        self.start_transfer(
            &host,
            Work::Download(Download {
                source,
                destination: downloads,
                if_exists: IfExists::Refuse,
            }),
        );
        Ok(())
    }

    /// Upload…'s first value: where on the Host. Its second step asks for
    /// the file.
    pub(super) fn upload_destination_chosen(&mut self, path: &str) -> Result<(), String> {
        let path = path.trim();
        if path.is_empty() {
            return Err("Type a directory or a file's path on the Host".to_owned());
        }
        let host = self.current().name().clone();
        let to = self.remote_path(path).to_string_lossy().into_owned();
        self.transfers.upload_to = Some((host, to));
        Ok(())
    }

    /// Upload…'s second value: the file on this computer.
    pub(super) fn upload_file_chosen(&mut self, file: &str) -> Result<(), String> {
        let Some((host, to)) = self.transfers.upload_to.clone() else {
            return Err("Choose where on the Host first".to_owned());
        };
        let file = expand_home(file.trim());
        if file.as_os_str().is_empty() {
            return Err("Type the path of a file on this computer".to_owned());
        }
        if !file.is_file() {
            return Err(format!("{} isn't a file on this computer", file.display()));
        }
        self.transfers.upload_to = None;
        self.start_transfer(
            &host,
            Work::Upload(Upload {
                source: UploadSource::File(file),
                destination: RemoteDestination::Path(PathBuf::from(to)),
                if_exists: IfExists::Refuse,
            }),
        );
        Ok(())
    }

    /// What Upload…'s first step starts with: the shell's directory.
    pub(super) fn upload_prefill(&self) -> String {
        match self.active_cwd() {
            Some(cwd) if cwd == Path::new("/") => "/".to_owned(),
            Some(cwd) => format!("{}/", cwd.display()),
            None => "~/".to_owned(),
        }
    }

    /// A path on the Host as typed: relative ones are in the active Tab's
    /// shell's directory, if it is known (else the home directory).
    fn remote_path(&self, typed: &str) -> PathBuf {
        let typed = Path::new(typed);
        match self.active_cwd() {
            Some(cwd) if typed.is_relative() && !typed.starts_with("~") => cwd.join(typed),
            _ => typed.to_owned(),
        }
    }

    /// The directory the active Tab's shell works in, as its shell
    /// integration last reported it: where Shift+drop copies files to.
    pub fn shell_directory(&self) -> Option<&Path> {
        self.active_tab()
            .and_then(|tab| tab.session())
            .and_then(|session| session.cwd())
    }

    fn active_cwd(&self) -> Option<PathBuf> {
        self.active_tab()
            .and_then(|tab| tab.session())
            .and_then(|session| session.cwd())
            .map(Path::to_owned)
    }

    /// The Downloads folder, made if it isn't there.
    fn downloads_dir(&self) -> Result<PathBuf, String> {
        let dir = match &self.transfers.downloads {
            Some(dir) => dir.clone(),
            None => downloads_folder().ok_or("no home directory to download into")?,
        };
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("cannot make {}: {error}", dir.display()))?;
        Ok(dir)
    }

    /// Queues `work` on the Transfer queue of the Host called `host`
    /// (made on first use).
    pub(super) fn start_transfer(&mut self, host: &HostName, work: Work) {
        self.start_transfers(host, vec![work]);
    }

    /// Queues each of `works`, in order.
    pub(super) fn start_transfers(&mut self, host: &HostName, works: Vec<Work>) {
        let Some((link, queue)) = self.transfer_queue(host) else {
            return;
        };
        if works.is_empty() {
            return;
        }
        let display = self.host_display_name(host);
        let inbox = self.inbox.clone();
        let wake = self.inbox.wake();
        self.core.runtime.spawn(async move {
            let made = queue.clone();
            let transfers = match queue.get(&link, wake).await {
                Ok((transfers, _)) => transfers,
                Err(error) => {
                    inbox.post(Message::TransferQueued(Err(error)));
                    return;
                }
            };
            for work in works {
                let (transfer, to) = match work {
                    Work::Upload(upload) => {
                        let to = match &upload.destination {
                            RemoteDestination::Path(path) => path.display().to_string(),
                            RemoteDestination::Drops { .. }
                            | RemoteDestination::DropFolder { .. } => "Drops".to_owned(),
                        };
                        (transfers.upload(upload), to)
                    }
                    Work::Download(download) => {
                        let to = download.destination.display().to_string();
                        (transfers.download(download), to)
                    }
                };
                inbox.post(Message::TransferQueued(Ok(Queued {
                    transfer,
                    to,
                    host: display.clone(),
                    queue: made.clone(),
                })));
            }
        });
    }

    /// A Transfer was queued (or the queue couldn't be made).
    pub(super) fn transfer_queued(
        &mut self,
        result: Result<Queued, String>,
        surface: &mut dyn Surface,
    ) {
        match result {
            Ok(Queued {
                transfer,
                to,
                host,
                queue,
            }) => {
                let toast = self.transfers.next_toast;
                self.transfers.next_toast += 1;
                self.transfers.shown.push(Shown {
                    transfer,
                    toast,
                    to,
                    host,
                    queue,
                    finished: None,
                    asked: false,
                });
                self.sync_transfers(surface);
            }
            Err(error) => {
                self.transfer_banner(format!("Nothing was copied: {error}"), surface);
            }
        }
    }

    /// Brings the progress view up to date with the Transfers, and asks
    /// the next overwrite question once nothing else is open.
    pub(super) fn sync_transfers(&mut self, surface: &mut dyn Surface) {
        if self.transfers.shown.is_empty() && self.transfers.asking.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut changed = false;
        let mut gone = Vec::new();
        let mut next_expiry: Option<Duration> = None;
        for shown in &mut self.transfers.shown {
            let status = shown.transfer.status();
            match &status.state {
                TransferState::Cancelled => {
                    gone.push(shown.toast);
                    continue;
                }
                TransferState::Finished { .. } => {
                    let finished = *shown.finished.get_or_insert(now);
                    let left = FINISHED_TOAST.saturating_sub(now - finished);
                    if left.is_zero() {
                        gone.push(shown.toast);
                        continue;
                    }
                    next_expiry = Some(next_expiry.map_or(left, |e| e.min(left)));
                }
                TransferState::Failed(error)
                    if error.kind() == TransferErrorKind::Exists && !shown.asked =>
                {
                    shown.asked = true;
                    self.transfers.asking.push_back(status.id);
                }
                _ => {}
            }
        }
        // Gone Transfers leave the view (and the queue's memory).
        for toast in gone {
            changed |= self.forget_shown(toast);
        }
        changed |= self.show_transfer_toasts(now);
        if let Some(left) = next_expiry {
            let wake = self.inbox.wake();
            self.core.runtime.spawn(async move {
                tokio::time::sleep(left + Duration::from_millis(10)).await;
                wake();
            });
        }
        self.ask_next_question(surface);
        if changed {
            surface.request_redraw();
        }
    }

    /// Puts the Transfers' toasts in the view; `true` if any changed.
    /// Progress alone is redrawn at most every [`PROGRESS_INTERVAL`].
    fn show_transfer_toasts(&mut self, now: Instant) -> bool {
        let statuses: Vec<(u64, TransferStatus, String)> = self
            .transfers
            .shown
            .iter()
            .map(|shown| (shown.toast, shown.transfer.status(), shown.to.clone()))
            .collect();
        // The ones that need the user first: running, interrupted,
        // failed; then the queued ones; finished last.
        let mut order: Vec<_> = statuses.iter().collect();
        order.sort_by_key(|(toast, status, _)| (rank(&status.state), *toast));
        let (shown, rest) = if order.len() > Toasts::VISIBLE {
            order.split_at(Toasts::VISIBLE - 1)
        } else {
            (&order[..], &[][..])
        };
        let mut wanted: Vec<Toast> = shown
            .iter()
            .rev()
            .map(|(toast, status, to)| transfer_toast(*toast, status, to))
            .collect();
        if !rest.is_empty() {
            wanted.insert(
                0,
                Toast::new(MORE_TOAST, format!("{} more Transfers", rest.len()))
                    .with_action(CANCEL_ALL, "Cancel all"),
            );
        }
        let current: Vec<Toast> = self
            .view
            .ui()
            .toasts()
            .iter()
            .filter(|toast| toast.id >= MORE_TOAST)
            .cloned()
            .collect();
        if current == wanted {
            return false;
        }
        let progress_only = current.len() == wanted.len()
            && current.iter().zip(&wanted).all(|(old, new)| {
                old == new || (old.id == new.id && old.progress.is_some() && new.progress.is_some())
            });
        if progress_only
            && self
                .transfers
                .progress_drawn
                .is_some_and(|drawn| now - drawn < PROGRESS_INTERVAL)
        {
            // Come back for it, in case nothing else wakes the window.
            let wake = self.inbox.wake();
            self.core.runtime.spawn(async move {
                tokio::time::sleep(PROGRESS_INTERVAL).await;
                wake();
            });
            return false;
        }
        self.transfers.progress_drawn = Some(now);
        let toasts = self.view.ui_mut().toasts_mut();
        for toast in &current {
            toasts.dismiss(toast.id);
        }
        for toast in wanted {
            toasts.show(toast);
        }
        true
    }

    /// Takes a Transfer out of the view; `true` if it was there.
    fn forget_shown(&mut self, toast: u64) -> bool {
        let Some(index) = self.transfers.shown.iter().position(|s| s.toast == toast) else {
            return false;
        };
        let shown = self.transfers.shown.remove(index);
        let id = shown.transfer.id();
        self.transfers.asking.retain(|asked| *asked != id);
        if let Some(transfers) = shown.queue.made() {
            transfers.forget(id);
        }
        true
    }

    /// A button of a Transfer's toast: `false` if the toast isn't one.
    pub(super) fn transfer_toast_action(&mut self, toast: u64, action: &str) -> bool {
        if toast == MORE_TOAST {
            if action == CANCEL_ALL {
                for shown in &self.transfers.shown {
                    if !shown.transfer.status().state.is_settled()
                        || matches!(
                            shown.transfer.status().state,
                            TransferState::Interrupted { .. }
                        )
                    {
                        shown.transfer.cancel();
                    }
                }
            }
            return true;
        }
        let Some(shown) = self.transfers.shown.iter().find(|s| s.toast == toast) else {
            return false;
        };
        match action {
            CANCEL => shown.transfer.cancel(),
            RETRY => {
                let id = shown.transfer.id();
                if let Some(transfers) = shown.queue.made() {
                    transfers.retry(id, None);
                }
            }
            _ => {}
        }
        true
    }

    /// A Transfer's toast was closed: a settled Transfer leaves the view,
    /// a running or waiting one is cancelled. `false` if the toast isn't
    /// one.
    pub(super) fn transfer_toast_dismissed(&mut self, toast: u64) -> bool {
        if toast == MORE_TOAST {
            return true;
        }
        let Some(shown) = self.transfers.shown.iter().find(|s| s.toast == toast) else {
            return false;
        };
        match shown.transfer.status().state {
            TransferState::Queued | TransferState::Running | TransferState::Interrupted { .. } => {
                shown.transfer.cancel();
            }
            _ => {
                self.forget_shown(toast);
            }
        }
        true
    }

    /// Opens the next overwrite question, if one waits and nothing else is
    /// open.
    pub(super) fn ask_next_question(&mut self, surface: &mut dyn Surface) {
        if self.dialog.is_some() || self.view.ui().overlay().is_some() {
            return;
        }
        while let Some(id) = self.transfers.asking.pop_front() {
            let Some(shown) = self.transfers.shown.iter().find(|s| s.transfer.id() == id) else {
                continue;
            };
            let status = shown.transfer.status();
            let where_ = match status.direction {
                Direction::Upload => format!("{} on {}", shown.to, shown.host),
                Direction::Download => format!("{} on this computer", shown.to),
            };
            let dialog = Dialog::new(format!("Replace {}?", status.name))
                .with_body(format!(
                    "A file named {} is already in {where_}. Replace it, or keep both and \
                     give the new one a free name?",
                    status.name
                ))
                .with_button(DialogButton::new(SKIP, "Don't copy").as_cancel())
                .with_button(DialogButton::new(REPLACE, "Replace"))
                .with_button(DialogButton::new(KEEP_BOTH, "Keep both").as_default());
            self.open_window_dialog(WindowDialog::Overwrite(id), dialog, surface);
            return;
        }
    }

    /// The answer to Transfer `transfer`'s overwrite question (`button`;
    /// any other than Replace and Keep both doesn't copy the file). Its
    /// dialog is already closed.
    pub(super) fn transfer_question_answered(
        &mut self,
        transfer: TransferId,
        button: &str,
        surface: &mut dyn Surface,
    ) {
        let if_exists = match button {
            REPLACE => Some(IfExists::Replace),
            KEEP_BOTH => Some(IfExists::KeepBoth),
            _ => None,
        };
        let queue = (self.transfers.shown.iter())
            .find(|s| s.transfer.id() == transfer)
            .map(|s| s.queue.clone());
        match (if_exists, queue.as_ref().and_then(DropQueue::made)) {
            (Some(if_exists), Some(transfers)) => {
                transfers.retry(transfer, Some(if_exists));
            }
            _ => {
                if let Some(toast) = self
                    .transfers
                    .shown
                    .iter()
                    .find(|s| s.transfer.id() == transfer)
                    .map(|s| s.toast)
                {
                    self.forget_shown(toast);
                }
            }
        }
        self.sync_transfers(surface);
    }

    pub(super) fn transfer_banner(&mut self, text: String, surface: &mut dyn Surface) {
        let id = self.next_banner_id();
        self.show_banner(
            Banner::new(id, BannerKind::Warning, text).dismissible(),
            surface,
        );
    }
}

/// Where a Transfer's toast goes among the others: lower first.
fn rank(state: &TransferState) -> u8 {
    match state {
        TransferState::Running => 0,
        TransferState::Interrupted { .. } | TransferState::Failed(_) => 1,
        TransferState::Queued => 2,
        TransferState::Finished { .. } | TransferState::Cancelling | TransferState::Cancelled => 3,
    }
}

/// A Transfer's toast.
fn transfer_toast(id: u64, status: &TransferStatus, to: &str) -> Toast {
    let name = &status.name;
    let (verb, done_verb) = match status.direction {
        Direction::Upload => ("upload", "Uploaded"),
        Direction::Download => ("download", "Downloaded"),
    };
    match &status.state {
        TransferState::Queued => Toast::new(id, format!("Waiting to {verb} {name}"))
            .with_progress(0.0)
            .with_action(CANCEL, "Cancel"),
        TransferState::Running => {
            let text = match status.size {
                Some(size) => format!(
                    "{}ing {name} — {} of {}",
                    capitalised(verb),
                    bytes(status.done),
                    bytes(size)
                ),
                None => format!("{}ing {name}", capitalised(verb)),
            };
            let progress = match status.size {
                Some(0) => 1.0,
                // Quantised, so tiny steps don't redraw the window.
                Some(size) => ((status.done as f64 / size as f64) * 200.0).floor() as f32 / 200.0,
                None => 0.0,
            };
            Toast::new(id, text)
                .with_progress(progress)
                .with_action(CANCEL, "Cancel")
        }
        TransferState::Interrupted { .. } => {
            Toast::new(id, format!("{name}: interrupted, resumes once reconnected"))
                .with_action(RETRY, "Retry")
        }
        TransferState::Finished { path } => {
            let shown = path
                .parent()
                .map_or_else(|| to.to_owned(), |p| p.display().to_string());
            Toast::new(id, format!("{done_verb} {name} to {shown}"))
        }
        TransferState::Failed(error) if error.kind() == TransferErrorKind::Exists => {
            Toast::new(id, format!("{name} is already in {to}"))
        }
        TransferState::Failed(error) => {
            Toast::new(id, format!("Couldn't {verb} {name}: {}", error.message()))
                .with_action(RETRY, "Retry")
        }
        TransferState::Cancelling => Toast::new(id, format!("{name}: cancelling")),
        TransferState::Cancelled => Toast::new(id, format!("{name}: cancelled")),
    }
}

fn capitalised(verb: &str) -> String {
    let mut chars = verb.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// A size for people: three significant figures.
pub(crate) fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if n < 1000 {
        return format!("{n} B");
    }
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    let digits = if value >= 99.95 {
        0
    } else if value >= 9.995 {
        1
    } else {
        2
    };
    format!("{value:.digits$} {}", UNITS[unit])
}

/// A local path's last part, for messages.
fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// `~` and `~/…` on this computer.
fn expand_home(path: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match (path, home) {
        ("~", Some(home)) => home,
        (path, Some(home)) if path.starts_with("~/") => home.join(&path[2..]),
        (path, _) => PathBuf::from(path),
    }
}

/// This computer's Downloads folder: `XDG_DOWNLOAD_DIR` from the
/// environment or `user-dirs.dirs` (as xdg-user-dirs writes it), else
/// `~/Downloads`.
pub(crate) fn downloads_folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())?;
    if let Some(dir) = std::env::var_os("XDG_DOWNLOAD_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
    {
        return Some(dir);
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let from_file = std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| user_dirs_download(&text, &home));
    Some(from_file.unwrap_or_else(|| home.join("Downloads")))
}

/// `XDG_DOWNLOAD_DIR` in a `user-dirs.dirs` file: `"$HOME/…"` or an
/// absolute path, in double quotes. The home directory itself means none
/// (xdg-user-dirs' way of turning one off).
fn user_dirs_download(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text.lines().find_map(|line| {
        line.trim()
            .strip_prefix("XDG_DOWNLOAD_DIR=")
            .map(|value| value.trim().trim_matches('"').to_owned())
    })?;
    let dir = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None if value.starts_with('/') => PathBuf::from(value),
        None => return None,
    };
    (dir != home).then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_with_three_figures() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(1000), "1.00 KB");
        assert_eq!(bytes(12_345), "12.3 KB");
        assert_eq!(bytes(123_456), "123 KB");
        assert_eq!(bytes(999_999), "1.00 MB");
        assert_eq!(bytes(5_250_000_000), "5.25 GB");
    }

    #[test]
    fn the_downloads_folder_comes_from_user_dirs() {
        let home = Path::new("/home/u");
        let text =
            "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOWNLOAD_DIR=\"$HOME/Télécharg\"\n";
        assert_eq!(
            user_dirs_download(text, home),
            Some(PathBuf::from("/home/u/Télécharg"))
        );
        assert_eq!(
            user_dirs_download("XDG_DOWNLOAD_DIR=\"/data/dl\"", home),
            Some(PathBuf::from("/data/dl"))
        );
        // Turned off, or not there.
        assert_eq!(
            user_dirs_download("XDG_DOWNLOAD_DIR=\"$HOME/\"", home),
            None
        );
        assert_eq!(user_dirs_download("XDG_MUSIC_DIR=\"$HOME/M\"", home), None);
    }
}
