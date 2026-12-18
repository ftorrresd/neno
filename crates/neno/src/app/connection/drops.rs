//! Drops by drag and drop (ticket 33): files dragged onto a Tab are copied
//! into its Session's private Drops folder on the Host, and their paths are
//! typed into the Session, so a coding agent running there can read them.
//!
//! - The Tab is the one under the pointer in the title bar, else the one
//!   shown. Each Drop records that Tab's Session and its generation when
//!   the files are let go, so switching Tabs meanwhile changes nothing.
//! - The files are queued on the Host's Transfer queue (one per window,
//!   [`DropQueue`]), each its own Transfer that succeeds or fails on its
//!   own; the paths are typed in the order they were dropped.
//! - A path is typed only into that Session, while it is still attached,
//!   with the same generation (not Recovered meanwhile), and while this
//!   window holds Control. It is quoted only when the shell needs it,
//!   pasted bracketed when the program turned that on, and followed by a
//!   space, never Enter. A path with control characters is never typed.
//!   When it can't be typed, a banner shows it (with a button that copies
//!   it).
//! - A folder, or a file over [`LARGE_DROP`], is asked about first. A
//!   folder is Dropped whole, keeping its layout, into a folder of its own
//!   (`project-1` if `project` is taken: nothing is ever replaced), and its
//!   path is typed once all of it has arrived.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use neno_client_core::bridge::Launcher;
use neno_client_core::transfer::{
    IfExists, RemoteDestination, TransferOptions, TransferState, Transfers, Upload, UploadSource,
};
use neno_platform::Clipboard;
use neno_render::ui::{Banner, BannerKind, Dialog, DialogButton, TitleBarHit};
use neno_vt::encode_paste;
use tokio::sync::OnceCell;

use super::super::core::{HostLink, Message, Wake};
use super::super::surface::Surface;
use super::{Connection, Link};

/// Files bigger than this are asked about before they are Dropped.
pub(crate) const LARGE_DROP: u64 = 100 * 1024 * 1024;

/// The most files a folder Dropped whole may hold.
const MAX_FOLDER_FILES: usize = 10_000;

/// The Drop question's buttons.
const DROP: &str = "drop";
const DONT_DROP: &str = "dont-drop";

/// A Drop banner's button: copies the path.
const COPY_PATH: &str = "copy-path";

/// Where a Drop's path goes: the Tab and its Session as they were when the
/// files were let go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DropTarget {
    pub tab: u64,
    pub session_id: String,
    pub generation: u64,
}

/// A Drop that finished copying, or failed.
#[derive(Debug)]
pub(crate) struct DropDone {
    pub target: DropTarget,
    /// What was dropped (the local file or folder's name).
    pub name: String,
    /// Its path on the Host.
    pub result: Result<PathBuf, String>,
}

/// One thing dropped: a file, a folder with the files in it, or bytes
/// under a name (a pasted image).
#[derive(Clone, Debug)]
pub(super) enum Item {
    File(PathBuf),
    Folder {
        path: PathBuf,
        /// Its files, relative to it.
        files: Vec<PathBuf>,
    },
    Bytes {
        name: String,
        data: Arc<[u8]>,
    },
}

impl Item {
    fn name(&self) -> String {
        let path = match self {
            Item::File(path) | Item::Folder { path, .. } => path,
            Item::Bytes { name, .. } => return name.clone(),
        };
        display_name(path)
    }
}

/// Drops waiting for the user's answer.
pub(super) struct DropQuestion {
    target: DropTarget,
    items: Vec<Item>,
}

/// The window's Drop state.
#[derive(Default)]
pub(super) struct DropState {
    /// The Host's Transfer queue, made at the first Drop or Transfer.
    pub queue: DropQueue,
    /// The open Drop question.
    pub question: Option<DropQuestion>,
    /// Paths shown in banners, by banner, for their copy button.
    shown: Vec<(u64, String)>,
}

/// The Host's Transfer queue, made when it is first needed (on the client
/// core: the launcher of the Release new Sessions use, on the window's
/// Connection), together with whether its `neno-server` Drops folders.
/// After the Connection reconnects, the queue moves to the new link and
/// resumes what was Interrupted. Transfers (ticket 35) share it: it wakes
/// the window whenever a Transfer's status changes.
#[derive(Clone, Default)]
pub(crate) struct DropQueue(Arc<OnceCell<Queue>>);

struct Queue {
    transfers: Transfers,
    /// The launcher the queue uses now.
    launcher: Mutex<Launcher>,
}

impl DropQueue {
    /// The queue, made on first use, on the Connection's current link.
    pub async fn get(&self, link: &HostLink, wake: Wake) -> Result<(&Transfers, bool), String> {
        let (launcher, folders) = link.transfer_launcher().await?;
        let queue = self
            .0
            .get_or_init(|| async {
                let options = TransferOptions {
                    on_activity: Some(Arc::new(move || wake())),
                    ..TransferOptions::default()
                };
                Queue {
                    transfers: Transfers::new(launcher.clone(), options),
                    launcher: Mutex::new(launcher.clone()),
                }
            })
            .await;
        {
            let mut current = queue.launcher.lock().unwrap_or_else(|e| e.into_inner());
            if !same_link(&current, &launcher) {
                queue.transfers.reconnect(launcher.clone());
                *current = launcher;
            }
        }
        Ok((&queue.transfers, folders))
    }

    /// The queue, if it was made.
    pub fn made(&self) -> Option<&Transfers> {
        self.0.get().map(|queue| &queue.transfers)
    }
}

/// Whether two launchers start channels on the same link.
fn same_link(a: &Launcher, b: &Launcher) -> bool {
    match (a, b) {
        (
            Launcher::Ssh {
                connection: a,
                server_path: path_a,
            },
            Launcher::Ssh {
                connection: b,
                server_path: path_b,
            },
        ) => Arc::ptr_eq(a, b) && path_a == path_b,
        (
            Launcher::Local {
                program: a,
                env: env_a,
            },
            Launcher::Local {
                program: b,
                env: env_b,
            },
        ) => a == b && env_a == env_b,
        _ => false,
    }
}

impl Connection {
    /// Files let go over the window at `(x, y)`.
    pub(super) fn files_dropped(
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
        let target = tab
            .and_then(|id| self.tabs.iter_mut().find(|t| t.id == id))
            .and_then(|tab| {
                let id = tab.id;
                let session = tab.attached()?;
                Some(DropTarget {
                    tab: id,
                    session_id: session.session_id().to_owned(),
                    generation: session.generation(),
                })
            });
        let Some(target) = target.filter(|_| matches!(self.link, Link::Connected(_))) else {
            self.drop_banner(
                BannerKind::Warning,
                "Nothing was Dropped: the Tab has no Session attached".to_owned(),
                None,
                surface,
            );
            return;
        };
        let mut now = Vec::new();
        let mut ask = Vec::new();
        for path in paths {
            match look_at(&path) {
                Ok(Looked::File(size)) if size > LARGE_DROP => ask.push(Item::File(path)),
                Ok(Looked::File(_)) => now.push(Item::File(path)),
                Ok(Looked::Folder(files)) => ask.push(Item::Folder { path, files }),
                Err(error) => self.drop_banner(
                    BannerKind::Warning,
                    format!("Couldn't Drop {}: {error}", display_name(&path)),
                    None,
                    surface,
                ),
            }
        }
        self.start_drops(target.clone(), now);
        if !ask.is_empty() {
            self.ask_about_drops(target, ask, surface);
        }
    }

    /// A button of the open Drop question: `false` if none is open.
    pub(super) fn drop_question_answered(
        &mut self,
        button: &str,
        surface: &mut dyn Surface,
    ) -> bool {
        let Some(question) = self.drops.question.take() else {
            return false;
        };
        self.view.ui_mut().close_overlay();
        surface.request_redraw();
        if button == DROP {
            self.start_drops(question.target, question.items);
        }
        true
    }

    /// A Drop finished copying or failed.
    pub(super) fn dropped(&mut self, done: DropDone, surface: &mut dyn Surface) {
        let DropDone {
            target,
            name,
            result,
        } = done;
        let path = match result {
            Ok(path) => path,
            Err(error) => {
                self.drop_banner(
                    BannerKind::Warning,
                    format!("Couldn't Drop {name}: {error}"),
                    None,
                    surface,
                );
                return;
            }
        };
        let shown = path.to_string_lossy().into_owned();
        let why = match self.type_drop(&target, &path) {
            Ok(()) => return,
            Err(why) => why,
        };
        self.drop_banner(
            BannerKind::Info,
            format!("Dropped {name} at {shown} (not typed: {why})"),
            Some(shown),
            surface,
        );
    }

    /// A Drop banner's copy button: `false` if `banner` isn't one.
    pub(super) fn drop_banner_action(
        &mut self,
        banner: u64,
        action: &str,
        surface: &mut dyn Surface,
    ) -> bool {
        let Some(index) = self.drops.shown.iter().position(|(id, _)| *id == banner) else {
            return false;
        };
        if action == COPY_PATH {
            let (_, path) = self.drops.shown.remove(index);
            surface.set_clipboard(Clipboard::Standard, path);
            self.remove_banner(banner, surface);
        }
        true
    }

    /// Forgets a Drop banner that went.
    pub(super) fn drop_banner_gone(&mut self, banner: u64) {
        self.drops.shown.retain(|(id, _)| *id != banner);
    }

    /// Types a Drop's path into its Session, if that is still safe; else
    /// why not.
    fn type_drop(&mut self, target: &DropTarget, path: &Path) -> Result<(), &'static str> {
        let Some(text) = typed_path(path) else {
            return Err("its path has characters that can't be typed");
        };
        let session = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == target.tab && tab.session_id() == Some(&target.session_id))
            .and_then(|tab| tab.attached())
            .ok_or("its Session isn't attached in this window any more")?;
        if session.generation() != target.generation {
            return Err("its Session was Recovered meanwhile");
        }
        if !session.in_control() {
            return Err("another window has Control of its Session");
        }
        let terminal = session
            .terminal()
            .ok_or("its Session isn't attached in this window any more")?;
        let bytes = typed_bytes(&text, terminal.dec_mode(2004));
        session
            .input(bytes)
            .map_err(|_| "its Session didn't take the input")
    }

    /// Asks before Dropping folders and very large files.
    fn ask_about_drops(&mut self, target: DropTarget, items: Vec<Item>, surface: &mut dyn Surface) {
        let mut lines = Vec::new();
        for item in &items {
            match item {
                Item::File(path) => lines.push(format!(
                    "{} is {}.",
                    display_name(path),
                    size_text(std::fs::metadata(path).map_or(0, |m| m.len()))
                )),
                Item::Bytes { name, data } => {
                    lines.push(format!("{name} is {}.", size_text(data.len() as u64)))
                }
                Item::Folder { path, files } => {
                    let size: u64 = files
                        .iter()
                        .filter_map(|file| std::fs::metadata(path.join(file)).ok())
                        .map(|meta| meta.len())
                        .sum();
                    lines.push(format!(
                        "{} is a folder: {} {}, {}.",
                        display_name(path),
                        files.len(),
                        if files.len() == 1 { "file" } else { "files" },
                        size_text(size)
                    ));
                }
            }
        }
        let title = if items.len() == 1 {
            format!("Drop {}?", items[0].name())
        } else {
            format!("Drop these {}?", items.len())
        };
        let dialog = Dialog::new(title)
            .with_body(format!(
                "{}\n\nIt is copied to {}, into the Session's Drops folder, which is \
                 deleted when the Session ends.",
                lines.join("\n"),
                self.host.name
            ))
            .with_button(DialogButton::new(DONT_DROP, "Don't Drop").as_cancel())
            .with_button(DialogButton::new(DROP, "Drop").as_default());
        // A question replaces whatever dialog or menu was open.
        self.renaming = None;
        self.menu = None;
        self.displace_window_dialog();
        self.view.ui_mut().close_overlay();
        self.view.ui_mut().open_dialog(dialog);
        self.drops.question = Some(DropQuestion { target, items });
        surface.request_redraw();
    }

    /// Queues `items` for the Host, in order, and reports each as it
    /// settles.
    pub(super) fn start_drops(&mut self, target: DropTarget, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        let Link::Connected(link) = &self.link else {
            return;
        };
        let link = link.clone();
        let queue = self.drops.queue.clone();
        let inbox = self.inbox.clone();
        let wake = self.inbox.wake();
        self.core.runtime.spawn(async move {
            let post = |name: String, result| {
                inbox.post(Message::Dropped(DropDone {
                    target: target.clone(),
                    name,
                    result,
                }));
            };
            let (transfers, folders) = match queue.get(&link, wake).await {
                Ok(queue) => queue,
                Err(error) => {
                    for item in items {
                        post(item.name(), Err(error.clone()));
                    }
                    return;
                }
            };
            // One after another, so the paths are typed in order.
            for item in &items {
                let result = drop_item(transfers, folders, &target.session_id, item).await;
                post(item.name(), result);
            }
        });
    }

    /// Shows a banner about a Drop; `path` is put on the clipboard by its
    /// button.
    pub(super) fn drop_banner(
        &mut self,
        kind: BannerKind,
        text: String,
        path: Option<String>,
        surface: &mut dyn Surface,
    ) {
        let id = self.next_banner;
        self.next_banner += 1;
        eprintln!("neno: {}: {text}", self.host.name);
        let mut banner = Banner::new(id, kind, text).dismissible();
        if let Some(path) = path {
            banner = banner.with_action(COPY_PATH, "Copy path");
            self.drops.shown.push((id, path));
        }
        self.show_banner(banner, surface);
    }
}

/// Copies one dropped thing to the Host; returns its path there. A file
/// is one Transfer, kept beside any file of the same name. A folder is one
/// per file, in a folder of its own: its first file makes it (under a free
/// name if its name is taken), the rest follow it there. Nothing is ever
/// replaced.
async fn drop_item(
    transfers: &Transfers,
    folders: bool,
    session_id: &str,
    item: &Item,
) -> Result<PathBuf, String> {
    let (path, files) = match item {
        Item::Bytes { name, data } => {
            let transfer = transfers.upload(Upload {
                source: UploadSource::Bytes {
                    name: name.clone(),
                    data: data.clone(),
                },
                destination: RemoteDestination::Drops {
                    session_id: session_id.to_owned(),
                },
                if_exists: IfExists::KeepBoth,
            });
            return settle(vec![transfer]).await;
        }
        Item::File(path) => {
            let transfer = transfers.upload(Upload {
                source: UploadSource::File(path.clone()),
                destination: RemoteDestination::Drops {
                    session_id: session_id.to_owned(),
                },
                if_exists: IfExists::KeepBoth,
            });
            return settle(vec![transfer]).await;
        }
        Item::Folder { path, files } => (path, files),
    };
    if !folders {
        return Err(
            "the neno-server there can't take folders; Update it, or drop the files".to_owned(),
        );
    }
    let Some((first, rest)) = files.split_first() else {
        return Err("the folder has no files".to_owned());
    };
    let upload = |file: &Path, top: &Path, new: bool| {
        let folder = match file.parent() {
            Some(parent) => top.join(parent),
            None => top.to_owned(),
        };
        transfers.upload(Upload {
            source: UploadSource::File(path.join(file)),
            destination: RemoteDestination::DropFolder {
                session_id: session_id.to_owned(),
                folder,
                new,
            },
            if_exists: IfExists::Refuse,
        })
    };
    let name = PathBuf::from(path.file_name().unwrap_or(path.as_os_str()));
    let landed = settle(vec![upload(first, &name, true)]).await?;
    // The folder made for it: as many levels up from its first file as
    // that file is deep in it.
    let folder = landed
        .ancestors()
        .nth(first.components().count())
        .map(Path::to_owned)
        .ok_or_else(|| format!("{} isn't in a folder", landed.display()))?;
    let top = PathBuf::from(folder.file_name().unwrap_or_default());
    let others = rest.iter().map(|file| upload(file, &top, false)).collect();
    settle(others).await?;
    Ok(folder)
}

/// Waits for Transfers; returns where the first one landed, or what
/// failed.
async fn settle(transfers: Vec<neno_client_core::transfer::Transfer>) -> Result<PathBuf, String> {
    let mut path = None;
    let mut failures = Vec::new();
    for mut transfer in transfers {
        let status = transfer.settled().await;
        match status.state {
            TransferState::Finished { path: remote } => {
                path.get_or_insert(remote);
            }
            TransferState::Failed(error) => {
                failures.push(format!("{}: {}", status.name, error.message()))
            }
            TransferState::Interrupted { reason } => {
                failures.push(format!("{}: interrupted ({reason})", status.name))
            }
            TransferState::Cancelled => failures.push(format!("{}: cancelled", status.name)),
            TransferState::Queued | TransferState::Running => {}
        }
    }
    if !failures.is_empty() {
        let more = failures.len().saturating_sub(3);
        let mut text = failures.into_iter().take(3).collect::<Vec<_>>().join("; ");
        if more > 0 {
            text.push_str(&format!("; and {more} more"));
        }
        return Err(text);
    }
    Ok(path.unwrap_or_default())
}

/// What a dropped path is.
enum Looked {
    /// A file of this size.
    File(u64),
    /// A folder with these files (relative to it).
    Folder(Vec<PathBuf>),
}

fn look_at(path: &Path) -> Result<Looked, String> {
    let meta = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if meta.is_file() {
        return Ok(Looked::File(meta.len()));
    }
    if !meta.is_dir() {
        return Err("it is neither a file nor a folder".to_owned());
    }
    let mut files = Vec::new();
    collect_files(path, Path::new(""), &mut files)?;
    files.sort();
    Ok(Looked::Folder(files))
}

/// The regular files under `root/relative`, relative to `root`. Symlinks
/// and special files are left out.
fn collect_files(root: &Path, relative: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(root.join(relative)).map_err(|error| error.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        let path = relative.join(entry.file_name());
        if kind.is_dir() {
            collect_files(root, &path, files)?;
        } else if kind.is_file() {
            if files.len() == MAX_FOLDER_FILES {
                return Err(format!("it holds more than {MAX_FOLDER_FILES} files"));
            }
            files.push(path);
        }
    }
    Ok(())
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(OsString::from)
        .unwrap_or_else(|| path.as_os_str().to_owned())
        .to_string_lossy()
        .into_owned()
}

fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// A Host path as typed: quoted for a POSIX shell only when it has to be.
/// `None` when it isn't UTF-8 or holds a control character, which would
/// reach the program as something other than the path.
pub(crate) fn typed_path(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    let plain = text.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '/' | '.' | '_' | '-' | '+' | ',' | ':' | '@' | '%')
    }) && !text.starts_with('-');
    Some(if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    })
}

/// What a typed path sends to the program: bracketed when it turned on
/// bracketed paste (mode 2004), then a space. Never Enter.
pub(crate) fn typed_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let mut bytes = encode_paste(text, bracketed);
    bytes.push(b' ');
    bytes
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    fn typed(path: &[u8]) -> Option<String> {
        typed_path(Path::new(std::ffi::OsStr::from_bytes(path)))
    }

    #[test]
    fn paths_are_quoted_only_when_needed() {
        assert_eq!(
            typed(b"/home/u/.cache/neno/drops/abc/shot-1.png").as_deref(),
            Some("/home/u/.cache/neno/drops/abc/shot-1.png")
        );
        assert_eq!(
            typed(b"/home/u/drops/a b.png").as_deref(),
            Some("'/home/u/drops/a b.png'")
        );
        assert_eq!(
            typed(b"/d/it's $HOME`x`*.txt").as_deref(),
            Some(r"'/d/it'\''s $HOME`x`*.txt'")
        );
        assert_eq!(
            typed("/d/café.txt".as_bytes()).as_deref(),
            Some("'/d/café.txt'")
        );
    }

    #[test]
    fn control_characters_and_non_utf8_are_never_typed() {
        assert_eq!(typed(b"/d/a\nrm -rf ~"), None);
        assert_eq!(typed(b"/d/a\x1b[201~b"), None);
        assert_eq!(typed(b"/d/a\x7fb"), None);
        assert_eq!(typed("/d/a\u{85}b".as_bytes()), None);
        assert_eq!(typed(b"/d/caf\xe9"), None);
    }

    #[test]
    fn a_typed_path_ends_in_a_space_never_enter() {
        assert_eq!(typed_bytes("/d/a.png", false), b"/d/a.png ");
        assert_eq!(
            typed_bytes("/d/a.png", true),
            b"\x1b[200~/d/a.png\x1b[201~ "
        );
    }
}
