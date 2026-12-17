//! Files dragged onto a window from a file manager (XDND on X11,
//! `wl_data_device` on Wayland), through winit's data transfer API.
//!
//! winit rejects every drag unless told otherwise, so a drag that offers a
//! `text/uri-list` is accepted (as a copy) when it enters a window, and the
//! list is fetched at once. When the files are let go, the window gets
//! [`crate::Event::FilesDropped`] with the local files' paths and where the
//! pointer was. Only `file:` URIs on this computer count; anything else (a
//! link from a browser) is left out.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Arc;

use winit::data_transfer::{DataTransferId, TypeHint, TypedData};
use winit::event_loop::{ActiveEventLoop, AsyncRequestSerial, DndAction};
use winit::window::WindowId;

/// A drag over a window.
struct Drag {
    id: DataTransferId,
    /// Where the pointer is, in physical pixels.
    position: (f64, f64),
    serial: Option<AsyncRequestSerial>,
    /// The URIs, once fetched.
    uris: Option<Vec<String>>,
    /// The files were let go.
    dropped: bool,
}

/// Files let go over a window: where, and which.
#[derive(Debug)]
pub(crate) struct Dropped {
    pub window: WindowId,
    pub position: (f64, f64),
    pub paths: Vec<PathBuf>,
}

/// The drags over the windows, one per window at most.
#[derive(Default)]
pub(crate) struct Drags {
    drags: HashMap<WindowId, Drag>,
}

impl Drags {
    /// A drag entered `window`: accept it if it carries files, and fetch
    /// them.
    pub fn entered(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        window: WindowId,
        id: DataTransferId,
        position: Option<(f64, f64)>,
    ) {
        let files = event_loop
            .data_transfer(id)
            .is_ok_and(|transfer| transfer.has_type(&TypeHint::UriList));
        let actions: &[DndAction] = if files { &[DndAction::Copy] } else { &[] };
        let _ = event_loop.set_valid_dnd_actions(id, actions);
        if !files {
            self.drags.remove(&window);
            return;
        }
        let serial = event_loop.fetch_data_transfer(id, &TypeHint::UriList).ok();
        self.drags.insert(
            window,
            Drag {
                id,
                position: position.unwrap_or((0.0, 0.0)),
                serial,
                uris: None,
                dropped: false,
            },
        );
    }

    /// The drag moved.
    pub fn moved(&mut self, window: WindowId, id: DataTransferId, position: (f64, f64)) {
        if let Some(drag) = self.drags.get_mut(&window).filter(|drag| drag.id == id) {
            drag.position = position;
        }
    }

    /// The files were let go. Returns them if they are already here.
    pub fn dropped(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        window: WindowId,
        id: DataTransferId,
    ) -> Option<Dropped> {
        let drag = self.drags.get_mut(&window).filter(|drag| drag.id == id)?;
        drag.dropped = true;
        // The fetch at entry failed: this is the last chance.
        if drag.serial.is_none() && drag.uris.is_none() {
            drag.serial = event_loop.fetch_data_transfer(id, &TypeHint::UriList).ok();
        }
        self.finish(window)
    }

    /// The drag left or was cancelled (a drop whose files are still
    /// coming stays).
    pub fn left(&mut self, window: WindowId, id: DataTransferId) {
        if self
            .drags
            .get(&window)
            .is_some_and(|drag| drag.id == id && !drag.dropped)
        {
            self.drags.remove(&window);
        }
    }

    /// Fetched data arrived: `None` if it isn't a drag's (a clipboard's).
    /// `Some(Some(_))` when the files were let go already.
    pub fn received(
        &mut self,
        serial: AsyncRequestSerial,
        value: &Arc<dyn TypedData>,
    ) -> Option<Option<Dropped>> {
        let (&window, drag) = self
            .drags
            .iter_mut()
            .find(|(_, drag)| drag.serial == Some(serial))?;
        match value.try_as_uris() {
            Ok(uris) => {
                drag.serial = None;
                drag.uris = Some(uris);
            }
            // Not all of it is here yet: another event follows.
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Some(None),
            Err(_) => {
                drag.serial = None;
                drag.uris = Some(Vec::new());
            }
        }
        Some(self.finish(window))
    }

    fn finish(&mut self, window: WindowId) -> Option<Dropped> {
        let drag = self.drags.get(&window)?;
        if !drag.dropped || drag.uris.is_none() {
            return None;
        }
        let drag = self.drags.remove(&window)?;
        Some(Dropped {
            window,
            position: drag.position,
            paths: file_paths(&drag.uris.unwrap_or_default(), &hostname()),
        })
    }
}

/// This computer's host name, which `file://host/…` URIs may carry.
fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .unwrap_or_default()
}

/// The local files a `text/uri-list` names (RFC 2483): `file:///path`,
/// `file://localhost/path` or `file://<this host>/path`, percent-decoded,
/// as bytes (file names need not be UTF-8). Comments, other schemes and
/// other hosts are left out.
pub(crate) fn file_paths(uris: &[String], hostname: &str) -> Vec<PathBuf> {
    uris.iter()
        .flat_map(|item| item.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|uri| {
            let scheme_end = uri.find(':')?;
            if !uri[..scheme_end].eq_ignore_ascii_case("file") {
                return None;
            }
            let rest = &uri[scheme_end + 1..];
            let path = match rest.strip_prefix("//") {
                Some(authority_and_path) => {
                    let slash = authority_and_path.find('/')?;
                    let host = &authority_and_path[..slash];
                    let local = host.is_empty()
                        || host.eq_ignore_ascii_case("localhost")
                        || (!hostname.is_empty() && host.eq_ignore_ascii_case(hostname));
                    if !local {
                        return None;
                    }
                    &authority_and_path[slash..]
                }
                // `file:/path`.
                None if rest.starts_with('/') => rest,
                None => return None,
            };
            // A query or fragment isn't part of the path.
            let path = path.split(['?', '#']).next()?;
            let bytes = percent_decode(path)?;
            if bytes.contains(&0) {
                return None;
            }
            Some(PathBuf::from(OsString::from_vec(bytes)))
        })
        .collect()
}

fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            let hex = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    fn paths(list: &str) -> Vec<PathBuf> {
        file_paths(&[list.to_owned()], "laptop")
    }

    #[test]
    fn a_uri_list_gives_local_files() {
        assert_eq!(
            paths(
                "file:///home/u/a%20b.png\r\n\
                 # a comment from X11\r\n\
                 file://localhost/tmp/x.txt\r\n\
                 file://LAPTOP/tmp/mine\r\n\
                 file:/etc/hosts\r\n"
            ),
            [
                PathBuf::from("/home/u/a b.png"),
                PathBuf::from("/tmp/x.txt"),
                PathBuf::from("/tmp/mine"),
                PathBuf::from("/etc/hosts"),
            ]
        );
    }

    #[test]
    fn other_hosts_and_schemes_are_left_out() {
        assert!(paths("file://server/share/a.txt\nhttps://example.com/a.png\nfoo").is_empty());
    }

    #[test]
    fn names_need_not_be_utf8_but_cannot_hold_nul() {
        let got = paths("file:///tmp/caf%E9\nfile:///tmp/a%00b\nfile:///tmp/bad%zz");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].as_os_str().as_bytes(), b"/tmp/caf\xe9");
    }

    #[test]
    fn each_item_may_be_a_line_or_a_list() {
        let got = file_paths(
            &["file:///a".to_owned(), "file:///b\nfile:///c".to_owned()],
            "",
        );
        assert_eq!(
            got,
            [
                PathBuf::from("/a"),
                PathBuf::from("/b"),
                PathBuf::from("/c")
            ]
        );
    }
}
