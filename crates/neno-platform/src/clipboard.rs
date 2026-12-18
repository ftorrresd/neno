//! Text on the clipboard and the primary selection, through winit's data
//! transfer API (X11 selections, Wayland `wl_data_device` and
//! `zwp_primary_selection`).
//!
//! winit's clipboard calls need the event loop, which the [`crate::App`]
//! doesn't hold, so a [`crate::Window`] only queues what it is asked
//! ([`crate::Window::set_clipboard`], [`crate::Window::read_clipboard`]) and
//! the runner serves the queues before the loop sleeps. A read answers with
//! [`crate::Event::ClipboardText`] to the window that asked.
//!
//! A paste ([`crate::Window::read_paste`]) takes the clipboard's text, or,
//! when it holds no text but a PNG image (a screenshot), the image:
//! [`crate::Event::ClipboardImage`]. Clipboard images come from other
//! programs, so they are bounded ([`MAX_CLIPBOARD_IMAGE`]) and must start
//! like a PNG file; neno never decodes them. winit reads all of the data
//! into memory before neno sees it, so the bound limits what neno keeps
//! and sends on, not what the display library reads.
//!
//! On Wayland, setting the clipboard takes the serial of an input event, so
//! a write before the first key press or click of this process is refused;
//! the newest such write is kept and tried again after the next input
//! event.

use std::collections::HashMap;
use std::io::{BufRead, Read};
use std::ops::ControlFlow;
use std::sync::Arc;

use winit::data_transfer::{DataTransfer, DataTransferSendBuilder, TypeHint, TypedData};
use winit::error::TransferError;
use winit::event_loop::{ActiveEventLoop, AsyncRequestSerial};
use winit::window::WindowId;

use crate::runner::Event;

/// Which clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Clipboard {
    /// The clipboard: copy and paste.
    Standard,
    /// The primary selection: the last text selected, pasted with the
    /// middle button (X11; Wayland compositors with the primary-selection
    /// protocol). Ignored where there is none.
    Primary,
}

/// The largest clipboard image taken, in bytes: a PNG screenshot of
/// several 4K screens fits.
pub const MAX_CLIPBOARD_IMAGE: usize = 64 * 1024 * 1024;

/// The 8 bytes every PNG file starts with.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// Why an image on the clipboard wasn't taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardImageError {
    /// It is larger than [`MAX_CLIPBOARD_IMAGE`].
    TooLarge,
    /// It isn't a PNG image (the program offers only other formats, or
    /// the data doesn't look like a PNG file).
    NotPng,
    /// It couldn't be read.
    Unreadable(String),
}

impl std::fmt::Display for ClipboardImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClipboardImageError::TooLarge => write!(
                f,
                "it is larger than {} MiB",
                MAX_CLIPBOARD_IMAGE / (1024 * 1024)
            ),
            ClipboardImageError::NotPng => write!(f, "it isn't a PNG image"),
            ClipboardImageError::Unreadable(why) => write!(f, "it couldn't be read: {why}"),
        }
    }
}

impl std::error::Error for ClipboardImageError {}

/// What a window asked of the clipboards, in order.
#[derive(Debug)]
pub(crate) enum Request {
    Write(Clipboard, String),
    Read(Clipboard),
    /// The clipboard's text, else its PNG image.
    Paste,
}

/// What a read waiting for its data was for.
#[derive(Clone, Copy, Debug)]
enum Reading {
    Text(Clipboard),
    Image,
}

/// The runner's clipboard state: reads waiting for their data, and writes
/// waiting for an input event.
#[derive(Default)]
pub(crate) struct Clipboards {
    reads: HashMap<AsyncRequestSerial, (WindowId, Reading)>,
    waiting: Vec<(Clipboard, String)>,
    input_since_refusal: bool,
}

impl Clipboards {
    /// An input event arrived: the display server may take a write now.
    pub(crate) fn input(&mut self) {
        self.input_since_refusal = true;
    }

    /// Serves `requests` from `window`, in order. Returns the answers that
    /// are ready at once (nothing to paste).
    pub(crate) fn serve(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        window: WindowId,
        requests: Vec<Request>,
    ) -> Vec<Event> {
        let mut answers = Vec::new();
        for request in requests {
            match request {
                Request::Write(clipboard, text) => self.write(event_loop, clipboard, text),
                Request::Read(clipboard) => match read(event_loop, clipboard) {
                    Some(serial) => {
                        self.reads
                            .insert(serial, (window, Reading::Text(clipboard)));
                    }
                    None => answers.push(Event::ClipboardText {
                        clipboard,
                        text: None,
                    }),
                },
                Request::Paste => match read_paste(event_loop) {
                    Ok((serial, reading)) => {
                        self.reads.insert(serial, (window, reading));
                    }
                    Err(answer) => answers.push(answer),
                },
            }
        }
        answers
    }

    /// Tries the writes refused for want of an input event again, once one
    /// has arrived.
    pub(crate) fn retry(&mut self, event_loop: &dyn ActiveEventLoop) {
        if self.waiting.is_empty() || !self.input_since_refusal {
            return;
        }
        self.input_since_refusal = false;
        for (clipboard, text) in std::mem::take(&mut self.waiting) {
            if let Err(error) = write(event_loop, clipboard, text) {
                eprintln!("neno: cannot set the clipboard: {error}");
            }
        }
    }

    /// Data for a read arrived: the answer and the window it goes to.
    pub(crate) fn received(
        &mut self,
        serial: AsyncRequestSerial,
        value: &Arc<dyn TypedData>,
    ) -> Option<(WindowId, Event)> {
        let (window, reading) = self.reads.remove(&serial)?;
        let event = match reading {
            Reading::Text(clipboard) => {
                let text = match value.type_().hint() {
                    Some(TypeHint::Plaintext) => value.try_as_string().ok(),
                    _ => None,
                };
                Event::ClipboardText { clipboard, text }
            }
            Reading::Image => Event::ClipboardImage {
                image: match value.try_read() {
                    Some(reader) => png_image(reader),
                    None => Err(ClipboardImageError::Unreadable("no data came".to_owned())),
                },
            },
        };
        Some((window, event))
    }

    fn write(&mut self, event_loop: &dyn ActiveEventLoop, clipboard: Clipboard, text: String) {
        // A newer write replaces one still waiting.
        self.waiting.retain(|(waiting, _)| *waiting != clipboard);
        match write(event_loop, clipboard, text.clone()) {
            Ok(()) => {}
            // Wayland: "no seat has received input" yet.
            Err(TransferError::NotSupported(_)) => {
                self.input_since_refusal = false;
                self.waiting.push((clipboard, text));
            }
            Err(error) => eprintln!("neno: cannot set the clipboard: {error}"),
        }
    }
}

fn write(
    event_loop: &dyn ActiveEventLoop,
    clipboard: Clipboard,
    text: String,
) -> Result<(), TransferError> {
    let data = DataTransferSendBuilder::new(text)
        .with_type(TypeHint::Plaintext, |text: &String, _| Some(text.clone()))
        .build();
    match clipboard {
        Clipboard::Standard => event_loop.set_clipboard(data),
        Clipboard::Primary => match event_loop.primary_selection_ext() {
            Some(primary) => primary.set_primary_selection(data),
            None => Ok(()),
        },
    }
}

/// The PNG type: `image/png` on Wayland and X11.
const PNG: TypeHint = TypeHint::Image {
    extension_hint: Some("png"),
};

/// Starts reading what a paste takes from the clipboard: its text, else
/// its PNG image. When there is neither, the answer at once.
fn read_paste(event_loop: &dyn ActiveEventLoop) -> Result<(AsyncRequestSerial, Reading), Event> {
    let nothing = Event::ClipboardText {
        clipboard: Clipboard::Standard,
        text: None,
    };
    let Some(id) = event_loop.clipboard().ok().flatten() else {
        return Err(nothing);
    };
    let Ok(transfer) = event_loop.data_transfer(id) else {
        return Err(nothing);
    };
    let (hint, reading) = if transfer.has_type(&TypeHint::Plaintext) {
        (TypeHint::Plaintext, Reading::Text(Clipboard::Standard))
    } else if transfer.has_type(&PNG) {
        (PNG, Reading::Image)
    } else if has_image(transfer.as_ref()) {
        return Err(Event::ClipboardImage {
            image: Err(ClipboardImageError::NotPng),
        });
    } else {
        return Err(nothing);
    };
    match event_loop.fetch_data_transfer(id, &hint) {
        Ok(serial) => Ok((serial, reading)),
        Err(error) => Err(match reading {
            Reading::Text(_) => nothing,
            Reading::Image => Event::ClipboardImage {
                image: Err(ClipboardImageError::Unreadable(error.to_string())),
            },
        }),
    }
}

/// Whether `transfer` offers an image of any kind. (`has_type` with an
/// image of no particular extension matches none on X11.)
fn has_image(transfer: &dyn DataTransfer) -> bool {
    let mut found = false;
    transfer.for_each_available_type(&mut |type_| {
        if matches!(type_.hint(), Some(TypeHint::Image { .. })) {
            found = true;
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    found
}

/// A clipboard image's bytes, if they fit [`MAX_CLIPBOARD_IMAGE`] and
/// start like a PNG file. Reads at most one byte more than fits.
pub(crate) fn png_image(reader: impl BufRead) -> Result<Vec<u8>, ClipboardImageError> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_CLIPBOARD_IMAGE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ClipboardImageError::Unreadable(error.to_string()))?;
    if bytes.len() > MAX_CLIPBOARD_IMAGE {
        return Err(ClipboardImageError::TooLarge);
    }
    // The signature, then the IHDR chunk's length (13) and type.
    if bytes.len() < 16
        || bytes[..8] != PNG_SIGNATURE
        || bytes[8..16] != [0, 0, 0, 13, b'I', b'H', b'D', b'R']
    {
        return Err(ClipboardImageError::NotPng);
    }
    Ok(bytes)
}

/// Starts reading the text on `clipboard`; `None` if there is none.
fn read(event_loop: &dyn ActiveEventLoop, clipboard: Clipboard) -> Option<AsyncRequestSerial> {
    let id = match clipboard {
        Clipboard::Standard => event_loop.clipboard(),
        Clipboard::Primary => event_loop.primary_selection_ext()?.primary_selection(),
    };
    let id = id.ok().flatten()?;
    let transfer = event_loop.data_transfer(id).ok()?;
    if !transfer.has_type(&TypeHint::Plaintext) {
        return None;
    }
    event_loop
        .fetch_data_transfer(id, &TypeHint::Plaintext)
        .ok()
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};

    use super::*;

    fn png(extra: usize) -> Vec<u8> {
        let mut bytes = PNG_SIGNATURE.to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
        bytes.resize(bytes.len() + extra, 0);
        bytes
    }

    #[test]
    fn a_png_is_taken_as_it_is() {
        let bytes = png(100);
        assert_eq!(png_image(Cursor::new(bytes.clone())), Ok(bytes));
    }

    #[test]
    fn anything_that_doesnt_start_like_a_png_is_refused() {
        assert_eq!(
            png_image(Cursor::new(b"GIF89a....".to_vec())),
            Err(ClipboardImageError::NotPng)
        );
        assert_eq!(
            png_image(Cursor::new(PNG_SIGNATURE.to_vec())),
            Err(ClipboardImageError::NotPng)
        );
        assert_eq!(
            png_image(Cursor::new(Vec::new())),
            Err(ClipboardImageError::NotPng)
        );
    }

    #[test]
    fn an_image_over_the_bound_is_refused_without_reading_all_of_it() {
        let fits = png(MAX_CLIPBOARD_IMAGE - 16);
        assert_eq!(
            png_image(Cursor::new(fits)).map(|b| b.len()),
            Ok(MAX_CLIPBOARD_IMAGE)
        );
        // An endless stream of bytes: reading stops one past the bound.
        let endless = Cursor::new(png(0)).chain(std::io::repeat(0));
        let endless = std::io::BufReader::new(endless);
        assert_eq!(png_image(endless), Err(ClipboardImageError::TooLarge));
    }
}
