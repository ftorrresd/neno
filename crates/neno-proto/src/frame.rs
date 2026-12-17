//! Length-prefixed frames.

use std::fmt;
use std::io::{self, Read, Write};

use prost::Message;

use crate::{ENVELOPE_VERSION, Envelope, ErrorCode};

/// The largest payload a frame may carry: 1 MiB.
pub const MAX_FRAME_LEN: usize = 1024 * 1024;

/// The size of the big-endian `u32` length prefix.
pub const LENGTH_PREFIX_LEN: usize = 4;

/// A frame or envelope that breaks the protocol, with the code and request ID
/// to put in the [`crate::Error`] reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolError {
    /// What is wrong.
    pub code: ErrorCode,
    /// The request ID of the offending envelope, or 0 if it couldn't be read.
    pub request_id: u64,
    /// A human-readable explanation.
    pub message: String,
}

impl ProtocolError {
    /// A new error.
    pub fn new(code: ErrorCode, request_id: u64, message: impl Into<String>) -> ProtocolError {
        ProtocolError {
            code,
            request_id,
            message: message.into(),
        }
    }

    /// Whether the connection can't go on: after a bad length prefix the
    /// next frame can't be found.
    pub fn is_fatal(&self) -> bool {
        self.code == ErrorCode::FrameTooLarge
    }

    /// The [`crate::Error`] reply for the peer.
    pub fn to_envelope(&self) -> Envelope {
        Envelope::error(self.request_id, self.code, self.message.clone())
    }
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for ProtocolError {}

/// Why reading or writing a frame failed.
#[derive(Debug)]
pub enum FrameError {
    /// The stream failed, or ended inside a frame (`UnexpectedEof`).
    Io(io::Error),
    /// The frame broke the protocol.
    Protocol(ProtocolError),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::Io(error) => write!(f, "{error}"),
            FrameError::Protocol(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(error: io::Error) -> FrameError {
        FrameError::Io(error)
    }
}

impl From<ProtocolError> for FrameError {
    fn from(error: ProtocolError) -> FrameError {
        FrameError::Protocol(error)
    }
}

/// Encodes `envelope` as one frame: length prefix and payload.
pub fn encode_frame(envelope: &Envelope) -> Result<Vec<u8>, ProtocolError> {
    let len = envelope.encoded_len();
    if len > MAX_FRAME_LEN {
        return Err(too_large(envelope.request_id, len));
    }
    let mut frame = Vec::with_capacity(LENGTH_PREFIX_LEN + len);
    frame.extend_from_slice(&(len as u32).to_be_bytes());
    envelope
        .encode(&mut frame)
        .expect("a Vec grows to fit the envelope");
    Ok(frame)
}

/// The payload length a length prefix announces, if it is allowed.
pub fn frame_len(prefix: [u8; LENGTH_PREFIX_LEN]) -> Result<usize, ProtocolError> {
    let len = u32::from_be_bytes(prefix) as usize;
    if len > MAX_FRAME_LEN {
        return Err(too_large(0, len));
    }
    Ok(len)
}

fn too_large(request_id: u64, len: usize) -> ProtocolError {
    ProtocolError::new(
        ErrorCode::FrameTooLarge,
        request_id,
        format!("a frame of {len} bytes is over the {MAX_FRAME_LEN}-byte limit"),
    )
}

/// Decodes a frame's payload. The envelope it returns has the supported
/// version and a known message in `body`.
pub fn decode_payload(payload: &[u8]) -> Result<Envelope, ProtocolError> {
    let envelope = Envelope::decode(payload).map_err(|error| {
        ProtocolError::new(
            ErrorCode::MalformedFrame,
            0,
            format!("the frame is not a valid envelope: {error}"),
        )
    })?;
    if envelope.version != ENVELOPE_VERSION {
        return Err(ProtocolError::new(
            ErrorCode::UnsupportedVersion,
            envelope.request_id,
            format!(
                "envelope version {} is not supported; this Release speaks version {ENVELOPE_VERSION}",
                envelope.version
            ),
        ));
    }
    if envelope.body.is_none() {
        return Err(ProtocolError::new(
            ErrorCode::UnknownMessage,
            envelope.request_id,
            "the envelope carries no message this Release knows",
        ));
    }
    Ok(envelope)
}

/// Reads one frame. Returns `Ok(None)` if the stream ends cleanly before a
/// frame starts. A protocol error leaves the stream at the next frame,
/// unless [`ProtocolError::is_fatal`].
pub fn read_frame(reader: &mut impl Read) -> Result<Option<Envelope>, FrameError> {
    let mut prefix = [0; LENGTH_PREFIX_LEN];
    let mut filled = 0;
    while filled < prefix.len() {
        match reader.read(&mut prefix[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
            Ok(n) => filled += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut payload = vec![0; frame_len(prefix)?];
    reader.read_exact(&mut payload)?;
    Ok(Some(decode_payload(&payload)?))
}

/// Writes one frame.
pub fn write_frame(writer: &mut impl Write, envelope: &Envelope) -> Result<(), FrameError> {
    writer.write_all(&encode_frame(envelope)?)?;
    Ok(())
}
