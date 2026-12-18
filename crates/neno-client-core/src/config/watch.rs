//! Noticing that the config file was saved (inotify, no polling).

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;

/// How long the file must stay quiet before a change is reported, so that
/// an editor's several steps of one save are reported once.
const SETTLE: Duration = Duration::from_millis(50);
/// The longest a stream of changes delays the report.
const MAX_DELAY: Duration = Duration::from_millis(500);
/// How often to try again to watch a folder that doesn't exist.
const RETRY: Duration = Duration::from_secs(1);

/// Calls a function whenever the config file may have changed: written,
/// replaced by a rename (as most editors save), deleted or created. A
/// symlinked file (dotfiles) is followed to its target, also after the
/// link changes. Any change of a file in the themes folder next to it
/// ([`super::themes_folder`]) counts too, also once the folder is made. Pair it with [`super::LiveConfig::reload`], which tells
/// whether the contents really changed.
///
/// The function runs on the watcher's own thread, so it should only hand
/// the news on, for example by waking the GUI's event loop. Dropping the
/// watcher stops it.
#[derive(Debug)]
pub struct ConfigWatcher {
    stop: Option<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl ConfigWatcher {
    /// Starts watching the config file at `path`, creating its folder
    /// (mode 0700) if it is missing.
    pub fn start(path: &Path, on_change: impl Fn() + Send + 'static) -> io::Result<ConfigWatcher> {
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let inotify = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let (stop_reader, stop) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?;
        let mut watches = Watches {
            path: path.to_owned(),
            themes: super::themes_folder(path),
            names: HashMap::new(),
            complete: false,
        };
        watches.update(&inotify);
        let thread = std::thread::Builder::new()
            .name("neno-config-watch".into())
            .spawn(move || run(&inotify, &stop_reader, watches, on_change))?;
        Ok(ConfigWatcher {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        // Closing the pipe's write end wakes the thread up.
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The folders being watched, and which names in them are the config file:
/// the path itself, and the file a symlink there points to.
struct Watches {
    path: PathBuf,
    /// The themes folder: every name in it matters.
    themes: PathBuf,
    /// Watch descriptor → the names in that folder that matter (`None`:
    /// all of them).
    names: HashMap<i32, Option<Vec<OsString>>>,
    /// Whether every folder could be watched.
    complete: bool,
}

impl Watches {
    /// Watches the folders of the path and of its symlink's target, as
    /// they are now. Watches of folders that no longer matter stay, but
    /// their events are ignored.
    fn update(&mut self, inotify: &OwnedFd) {
        let mut files = vec![self.path.clone(), self.themes.clone()];
        if let Ok(target) = std::fs::canonicalize(&self.path)
            && target != self.path
        {
            files.push(target);
        }
        self.names.clear();
        self.complete = true;
        let flags = WatchFlags::CLOSE_WRITE
            | WatchFlags::MOVED_TO
            | WatchFlags::MOVED_FROM
            | WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF
            | WatchFlags::ONLYDIR;
        for file in files {
            let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
                continue;
            };
            let dir = if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            };
            match inotify::add_watch(inotify, dir, flags) {
                Ok(watch) => {
                    if let Some(names) = self.names.entry(watch).or_insert(Some(Vec::new())) {
                        names.push(name.to_owned());
                    }
                }
                Err(_) => self.complete = false,
            }
        }
        // A missing themes folder is noticed when it is made (its name is
        // watched in the config folder), so it leaves the watches complete.
        if let Ok(watch) = inotify::add_watch(inotify, &self.themes, flags) {
            self.names.insert(watch, None);
        }
    }

    /// Whether an event may mean the config file changed.
    fn matters(&self, watch: i32, flags: ReadFlags, name: Option<&OsStr>) -> bool {
        if flags.contains(ReadFlags::QUEUE_OVERFLOW) {
            return true;
        }
        let Some(names) = self.names.get(&watch) else {
            return false;
        };
        if flags.intersects(ReadFlags::IGNORED | ReadFlags::DELETE_SELF | ReadFlags::MOVE_SELF) {
            return true;
        }
        match names {
            None => true,
            Some(names) => name.is_some_and(|name| names.iter().any(|known| known == name)),
        }
    }
}

fn run(inotify: &OwnedFd, stop: &OwnedFd, mut watches: Watches, on_change: impl Fn()) {
    let mut buffer = [MaybeUninit::<u8>::uninit(); 4096];
    // When the first change of a burst that isn't reported yet was seen.
    let mut pending: Option<Instant> = None;
    loop {
        let timeout = if pending.is_some() {
            Some(SETTLE)
        } else if !watches.complete {
            Some(RETRY)
        } else {
            None
        };
        let timeout = timeout.map(|duration| Timespec::try_from(duration).unwrap());
        let mut fds = [
            PollFd::new(inotify, PollFlags::IN),
            PollFd::new(stop, PollFlags::IN),
        ];
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(_) => return,
        }
        if !fds[1].revents().is_empty() {
            return;
        }
        let mut changed = false;
        if !fds[0].revents().is_empty() {
            let mut reader = inotify::Reader::new(inotify, &mut buffer);
            loop {
                match reader.next() {
                    Ok(event) => {
                        let name = event
                            .file_name()
                            .map(|name| OsStr::from_bytes(name.to_bytes()));
                        changed |= watches.matters(event.wd(), event.events(), name);
                    }
                    Err(Errno::INTR) => {}
                    Err(Errno::AGAIN) => break,
                    Err(_) => return,
                }
            }
        }
        if changed {
            // A symlink may point elsewhere now, or a folder may be gone.
            watches.update(inotify);
            let first = *pending.get_or_insert_with(Instant::now);
            if first.elapsed() < MAX_DELAY {
                continue;
            }
        } else if pending.is_none() && !watches.complete {
            watches.update(inotify);
            if !watches.complete {
                continue;
            }
            // The folder is back: the file may have come with it.
        } else if pending.is_none() {
            continue;
        }
        pending = None;
        on_change();
    }
}
