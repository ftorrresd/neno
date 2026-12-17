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
//! On Wayland, setting the clipboard takes the serial of an input event, so
//! a write before the first key press or click of this process is refused;
//! the newest such write is kept and tried again after the next input
//! event.

use std::collections::HashMap;
use std::sync::Arc;

use winit::data_transfer::{DataTransferSendBuilder, TypeHint, TypedData};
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

/// What a window asked of the clipboards, in order.
#[derive(Debug)]
pub(crate) enum Request {
    Write(Clipboard, String),
    Read(Clipboard),
}

/// The runner's clipboard state: reads waiting for their data, and writes
/// waiting for an input event.
#[derive(Default)]
pub(crate) struct Clipboards {
    reads: HashMap<AsyncRequestSerial, (WindowId, Clipboard)>,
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
                        self.reads.insert(serial, (window, clipboard));
                    }
                    None => answers.push(Event::ClipboardText {
                        clipboard,
                        text: None,
                    }),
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
        let (window, clipboard) = self.reads.remove(&serial)?;
        let text = match value.type_().hint() {
            Some(TypeHint::Plaintext) => value.try_as_string().ok(),
            _ => None,
        };
        Some((window, Event::ClipboardText { clipboard, text }))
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
