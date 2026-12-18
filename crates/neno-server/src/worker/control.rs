//! Control: the right to type into the Session and set its size.
//!
//! While anything is attached, exactly one attached connection holds it.
//! Every attach takes it, except one resuming after a dropped link while
//! another Client holds it; a read-only attacher takes it back with
//! `TakeControl`; when the holder leaves, it passes to the attacher that
//! held it most recently before. Each grant gets a fresh random token, which
//! the holder's input and resizes must carry, so nothing sent under an
//! earlier grant is applied. Every other attacher is told who holds Control
//! (`ControlChanged`) whenever that changes.
//!
//! Input is fenced further. It must name the Session's generation, and each
//! input ID of a Client is considered once ([`InputLog`]): a repeat, such as
//! input whose delivery was uncertain sent again over a new connection, is
//! dropped without a reply.

use std::collections::HashMap;

use neno_proto::{
    ControlChanged, ErrorCode, Input, MAX_CLIENT_NAME_LEN, ProtocolError, Resize, TakeControl,
};

use super::clients::{ClientId, checked_size, internal, requested_size};
use super::{SessionState, log};

/// How many Clients' last input IDs are remembered. More Clients than this
/// typing into one Session forgets the one that typed least recently.
const INPUT_LOG_CLIENTS: usize = 64;

/// Who holds Control, and the fences on input.
pub(super) struct Control {
    holder: Option<ClientId>,
    /// The holder's token; 0 while nobody holds Control.
    token: u64,
    attachers: HashMap<ClientId, Attacher>,
    /// How many times Control was granted: orders [`Attacher::granted`].
    grants: u64,
    inputs: InputLog,
}

/// An attached connection, as Control sees it.
struct Attacher {
    /// The name of its computer, as it gave it.
    name: String,
    /// Its Client's ID, if it gave one (0 if not).
    client_id: u64,
    /// When it last took Control, as a grant count.
    granted: u64,
}

impl Control {
    pub(super) fn new() -> Control {
        Control {
            holder: None,
            token: 0,
            attachers: HashMap::new(),
            grants: 0,
            inputs: InputLog::default(),
        }
    }

    /// The connection in Control, if any.
    pub(super) fn holder(&self) -> Option<ClientId> {
        self.holder
    }

    /// Whether an attach by the Client `client_id` takes Control. Every
    /// attach does, except one resuming after a dropped link while another
    /// Client holds Control: a connection of the same Client (its dead
    /// one) doesn't count.
    pub(super) fn attach_takes_control(&self, client_id: u64, resume: bool) -> bool {
        let Some(holder) = self.holder.and_then(|holder| self.attachers.get(&holder)) else {
            return true;
        };
        !resume || (client_id != 0 && holder.client_id == client_id)
    }

    /// A connection attached, naming its computer `name`; it takes Control
    /// if `takes_control` (see [`Control::attach_takes_control`]). Returns
    /// its token, or 0 if it is read-only.
    pub(super) fn attach(
        &mut self,
        id: ClientId,
        name: String,
        client_id: u64,
        takes_control: bool,
    ) -> u64 {
        self.attachers.insert(
            id,
            Attacher {
                name,
                client_id,
                granted: 0,
            },
        );
        if takes_control { self.grant(id) } else { 0 }
    }

    /// Gives Control to an attached connection and returns its token. The
    /// holder asking again keeps the token it has.
    pub(super) fn grant(&mut self, id: ClientId) -> u64 {
        if self.holder == Some(id) {
            return self.token;
        }
        let Some(attacher) = self.attachers.get_mut(&id) else {
            return 0;
        };
        self.grants += 1;
        attacher.granted = self.grants;
        self.holder = Some(id);
        self.token = new_token(self.token);
        self.token
    }

    /// A connection detached or closed. If it held Control, Control passes
    /// to the attacher that held it most recently before, if one is left;
    /// returns whether the holder changed.
    pub(super) fn leave(&mut self, id: ClientId) -> bool {
        self.attachers.remove(&id);
        if self.holder != Some(id) {
            return false;
        }
        self.holder = None;
        self.token = 0;
        let next = self
            .attachers
            .iter()
            .max_by_key(|(_, attacher)| attacher.granted)
            .map(|(&next, _)| next);
        if let Some(next) = next {
            self.grant(next);
        }
        true
    }

    /// What connection `id` hears about Control.
    pub(super) fn changed_for(&self, id: ClientId) -> ControlChanged {
        let in_control = self.holder == Some(id);
        ControlChanged {
            in_control,
            control_token: if in_control { self.token } else { 0 },
            holder: self
                .holder
                .and_then(|holder| self.attachers.get(&holder))
                .map(|attacher| attacher.name.clone())
                .unwrap_or_default(),
        }
    }

    /// Checks that a request that needs Control comes from the holder,
    /// carrying the token of its current grant.
    pub(super) fn check(
        &self,
        id: ClientId,
        token: u64,
        request_id: u64,
    ) -> Result<(), ProtocolError> {
        let message = if self.holder != Some(id) {
            "this attacher is read-only: another attacher holds Control of the Session"
        } else if token != self.token {
            "the Control token is not the one this attacher was given last"
        } else {
            return Ok(());
        };
        Err(ProtocolError::new(
            ErrorCode::NotInControl,
            request_id,
            message,
        ))
    }

    /// Decides what becomes of input from connection `id`: `Ok(true)` to
    /// apply it, `Ok(false)` to drop it as a repeat. Every fence is checked,
    /// in this order: well-formed, this generation, Control, then an input
    /// ID the Client hasn't used yet (used from here on).
    pub(super) fn admit(
        &mut self,
        id: ClientId,
        input: &Input,
        generation: u64,
        request_id: u64,
    ) -> Result<bool, ProtocolError> {
        if input.client_id == 0 || input.input_id == 0 {
            return Err(ProtocolError::new(
                ErrorCode::InvalidArgument,
                request_id,
                "input needs a client ID and an input ID, neither of them 0",
            ));
        }
        if input.generation != generation {
            return Err(ProtocolError::new(
                ErrorCode::GenerationMismatch,
                request_id,
                format!(
                    "the input is for generation {} of the Session, which is at generation {generation}",
                    input.generation
                ),
            ));
        }
        // Control first: input refused for it doesn't use up an ID, so an
        // attacher that isn't in Control can't make the holder's input
        // look like repeats.
        self.check(id, input.control_token, request_id)?;
        Ok(self.inputs.first_use(input.client_id, input.input_id))
    }
}

/// The last input ID of each of the [`INPUT_LOG_CLIENTS`] Clients that sent
/// input most recently.
#[derive(Default)]
struct InputLog {
    /// Client ID → (last input ID, when it was last used).
    last: HashMap<u64, (u64, u64)>,
    uses: u64,
}

impl InputLog {
    /// Whether `input_id` is higher than any the Client used before; it
    /// counts as used from now on.
    fn first_use(&mut self, client: u64, input_id: u64) -> bool {
        self.uses += 1;
        if let Some((last, used)) = self.last.get_mut(&client) {
            *used = self.uses;
            if input_id <= *last {
                return false;
            }
            *last = input_id;
            return true;
        }
        if self.last.len() >= INPUT_LOG_CLIENTS {
            let least_recent = self
                .last
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(&client, _)| client);
            if let Some(client) = least_recent {
                self.last.remove(&client);
            }
        }
        self.last.insert(client, (input_id, self.uses));
        true
    }
}

/// A random token, never 0 and never `previous`.
fn new_token(previous: u64) -> u64 {
    let mut bytes = [0u8; 8];
    let token = match rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty()) {
        Ok(8) => u64::from_ne_bytes(bytes),
        result => {
            log(format_args!(
                "no random Control token ({result:?}); counting instead"
            ));
            previous.wrapping_add(0x9e37_79b9_7f4a_7c15)
        }
    };
    if token == 0 || token == previous {
        previous.wrapping_add(1).max(1)
    } else {
        token
    }
}

/// Checks the name an attacher gives its computer.
pub(super) fn client_name(name: &str, request_id: u64) -> Result<String, ProtocolError> {
    if name.len() > MAX_CLIENT_NAME_LEN || name.chars().any(char::is_control) {
        return Err(ProtocolError::new(
            ErrorCode::InvalidArgument,
            request_id,
            format!(
                "a client name has at most {MAX_CLIENT_NAME_LEN} bytes and no control characters"
            ),
        ));
    }
    Ok(name.to_owned())
}

impl SessionState {
    /// Input from an attached connection: queued for the PTY only if it
    /// passes every fence.
    pub(super) fn input(
        &mut self,
        id: ClientId,
        request_id: u64,
        input: &Input,
    ) -> Result<(), ProtocolError> {
        if self
            .clients
            .control
            .admit(id, input, self.generation, request_id)?
        {
            self.queue_input(&input.data);
        }
        Ok(())
    }

    /// A new size, taken only from the attacher in Control.
    pub(super) fn resize_request(
        &mut self,
        id: ClientId,
        request_id: u64,
        resize: &Resize,
    ) -> Result<(), ProtocolError> {
        self.clients
            .control
            .check(id, resize.control_token, request_id)?;
        let size = checked_size(request_id, resize.cols, resize.rows)?;
        self.resize(size)
            .map_err(|error| internal(request_id, &error))
    }

    /// A take-back request: the Session takes the attacher's size, then
    /// Control moves to it. It gets its token in the reply; the others hear
    /// who holds Control now.
    pub(super) fn take_control(
        &mut self,
        id: ClientId,
        request_id: u64,
        take: &TakeControl,
    ) -> Result<(), ProtocolError> {
        if let Some(size) = requested_size(request_id, take.cols, take.rows)? {
            self.resize(size)
                .map_err(|error| internal(request_id, &error))?;
        }
        let before = self.clients.control.holder();
        self.clients.control.grant(id);
        let changed = self.clients.control.changed_for(id);
        self.clients.send(
            id,
            neno_proto::Envelope::request(request_id, neno_proto::Body::ControlChanged(changed)),
        );
        if before != Some(id) {
            self.clients.tell_control(Some(id));
        }
        Ok(())
    }
}
