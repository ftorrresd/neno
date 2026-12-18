//! Control from an attacher's side: whether it holds Control of the Session
//! it is attached to, and the fences on what it types. The protocol's side
//! is described under "Control" in `messages.rs`.

use crate::{Attached, ControlChanged, Input, Resize, RunCommands};

/// What an attacher knows about Control of one Session, and the fences its
/// [`Input`] carries: the Client's ID, the token of its grant of Control,
/// the Session's generation and the next input ID.
///
/// Keep one per Client and Session for as long as the Client runs, across
/// connections, so input IDs keep growing. It queues nothing: input whose
/// delivery is uncertain when a connection drops is lost, never sent again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Control {
    client_id: u64,
    last_input_id: u64,
    generation: u64,
    /// 0 while read-only.
    token: u64,
    holder: String,
}

impl Control {
    /// Control for a Client whose ID is `client_id`: random and not 0. It
    /// holds nothing until it attaches.
    pub fn new(client_id: u64) -> Control {
        Control {
            client_id,
            last_input_id: 0,
            generation: 0,
            token: 0,
            holder: String::new(),
        }
    }

    /// The Client's ID.
    pub fn client_id(&self) -> u64 {
        self.client_id
    }

    /// The worker's reply to an attach: the attacher holds Control now,
    /// unless a resumed attach left it with `attached.holder`.
    pub fn attached(&mut self, attached: &Attached) {
        self.generation = attached.generation;
        self.token = attached.control_token;
        if self.token == 0 {
            self.holder.clone_from(&attached.holder);
        } else {
            self.holder.clear();
        }
    }

    /// A [`ControlChanged`] event, or the reply to a take-back request.
    pub fn changed(&mut self, changed: &ControlChanged) {
        self.token = if changed.in_control {
            changed.control_token
        } else {
            0
        };
        self.holder.clone_from(&changed.holder);
    }

    /// The connection to the worker is gone: nothing is taken from this
    /// attacher until it attaches again.
    pub fn detached(&mut self) {
        self.token = 0;
        self.holder.clear();
    }

    /// Whether this attacher holds Control: what it types is taken.
    pub fn in_control(&self) -> bool {
        self.token != 0
    }

    /// While read-only: the name of the computer whose attacher holds
    /// Control, as it gave it; empty if it gave none.
    pub fn holder(&self) -> &str {
        &self.holder
    }

    /// The generation of the Session as of the last attach.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// `data` as input, with the next input ID. The worker refuses it unless
    /// this attacher holds Control when it arrives.
    pub fn input(&mut self, data: Vec<u8>) -> Input {
        self.last_input_id += 1;
        Input {
            data,
            client_id: self.client_id,
            control_token: self.token,
            generation: self.generation,
            input_id: self.last_input_id,
        }
    }

    /// A new size for the Session. The worker refuses it unless this
    /// attacher holds Control when it arrives.
    pub fn resize(&self, cols: u32, rows: u32) -> Resize {
        Resize {
            cols,
            rows,
            control_token: self.token,
        }
    }

    /// A request to run `commands` in the Session again. The worker refuses
    /// it unless this attacher holds Control when it arrives.
    pub fn run_commands(&self, commands: Vec<String>) -> RunCommands {
        RunCommands {
            commands,
            control_token: self.token,
        }
    }
}
