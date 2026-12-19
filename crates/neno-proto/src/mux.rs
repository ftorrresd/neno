//! The mux: many channels over one byte stream (ADR 0018).
//!
//! A Client reaches a Host through one run of the user's own `ssh`, whose
//! remote command becomes `neno-server mux --stdio`. Everything the Client
//! needs on the Host travels inside that one stream: the control channel,
//! a terminal channel per attached Session and a channel per Transfer.
//! Each channel runs a program of an installed `neno-server` Release, as
//! an SSH exec channel would, and carries its stdin, stdout and stderr.
//!
//! # The stream
//!
//! The mux first writes [`PREAMBLE`], a line of its own, then nothing but
//! frames, framed like the bridge protocol (a 4-byte big-endian length, at
//! most [`crate::MAX_FRAME_LEN`], and an [`crate::Envelope`]); the Client
//! writes nothing but frames. Whatever comes before the preamble came from
//! the user's login scripts, and the Client skips it (at most
//! [`MAX_NOISE`] bytes).
//!
//! # Messages
//!
//! Every mux message is an event (request ID 0):
//!
//! 1. Mux → Client: [`MuxHello`](crate::MuxHello), once, at once: the mux's Release, the
//!    install directory and the Releases installed there.
//! 2. Client → mux: [`MuxOpen`] with a channel ID the Client chooses (never
//!    zero, never one still open), the Release (empty: the mux's own), the
//!    program ([`MuxProgram`]: `bridge --stdio` or `transfer --stdio`) and
//!    its storage quota. The mux starts that Release's `neno-server` with
//!    the program and `--storage-quota`, in the mux's own environment.
//! 3. Both ways: [`MuxData`]: the program's stdin from the Client, its
//!    stdout and stderr (`stderr` set) from the mux, in order per
//!    channel and per stream. A sender puts at most [`MAX_MUX_DATA`] bytes
//!    in one.
//! 4. Client → mux: [`MuxEof`](crate::MuxEof) ends the program's stdin once what came
//!    before is written; [`MuxClose`](crate::MuxClose) says the Client is done with the
//!    channel: its stdin ends and its output is dropped from then on.
//! 5. Mux → Client: [`MuxExit`](crate::MuxExit), exactly once per [`MuxOpen`], after the
//!    channel's last data: how the program ended, or why it never started
//!    (`refused`: an unknown Release, a channel ID in use). Nothing of the
//!    channel follows, and its ID may be opened again.
//!
//! A frame the mux can't use is answered with an [`crate::Error`] and
//! dropped, as the bridge does; a length prefix over the limit ends the
//! stream. When the Client's side of the stream ends, the mux ends every
//! program's stdin, waits briefly for them, and exits.
//!
//! # Flow control
//!
//! Revision 1 has none of its own: each side queues a channel's data until
//! the program (or the Client's reader) takes it. The bridge protocol bounds
//! what is in flight (a Transfer's window, a worker that drops an attacher
//! that falls behind). Per-channel credit is a later revision's.

use crate::{Body, Envelope, ErrorCode, MuxData, MuxOpen, MuxProgram, ProtocolError};

/// The mux protocol revision this Release speaks.
pub const MUX_REVISION: u32 = 1;

/// The line the mux writes before its first frame.
pub const PREAMBLE: &[u8] = b"neno-mux\n";

/// The most bytes the Client skips before [`PREAMBLE`].
pub const MAX_NOISE: usize = 64 * 1024;

/// The most bytes a sender puts in one [`MuxData`].
pub const MAX_MUX_DATA: usize = 64 * 1024;

/// A frame the Client sent the mux, checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToMux {
    /// Start a program on a channel.
    Open {
        /// The channel.
        channel: u32,
        /// The Release; `None` for the mux's own.
        release_id: Option<String>,
        /// What to run.
        program: MuxProgram,
        /// Its storage quota.
        storage_quota: u64,
    },
    /// Bytes for a channel's stdin.
    Data {
        /// The channel.
        channel: u32,
        /// The bytes.
        data: Vec<u8>,
    },
    /// End a channel's stdin.
    Eof(u32),
    /// The Client is done with a channel.
    Close(u32),
}

impl ToMux {
    /// Checks a decoded envelope from the Client: a mux message, for a
    /// nonzero channel, with a known program and a Release ID that can
    /// name a directory.
    pub fn from_envelope(envelope: Envelope) -> Result<ToMux, ProtocolError> {
        let request_id = envelope.request_id;
        let invalid = |message: &str| {
            ProtocolError::new(ErrorCode::InvalidArgument, request_id, message.to_owned())
        };
        let channel_of = |channel: u32| match channel {
            0 => Err(invalid("channel 0 doesn't exist: channel IDs start at 1")),
            channel => Ok(channel),
        };
        match envelope.body {
            Some(Body::MuxOpen(MuxOpen {
                channel,
                release_id,
                program,
                storage_quota,
            })) => {
                let channel = channel_of(channel)?;
                let program = match MuxProgram::try_from(program) {
                    Ok(MuxProgram::Bridge) => MuxProgram::Bridge,
                    Ok(MuxProgram::Transfer) => MuxProgram::Transfer,
                    _ => return Err(invalid("the mux runs only bridge and transfer")),
                };
                let release_id = match release_id.as_str() {
                    "" => None,
                    id if is_release_id(id) => Some(release_id),
                    _ => return Err(invalid("that is not a Release ID")),
                };
                Ok(ToMux::Open {
                    channel,
                    release_id,
                    program,
                    storage_quota,
                })
            }
            Some(Body::MuxData(MuxData { channel, data, .. })) => Ok(ToMux::Data {
                channel: channel_of(channel)?,
                data,
            }),
            Some(Body::MuxEof(eof)) => Ok(ToMux::Eof(channel_of(eof.channel)?)),
            Some(Body::MuxClose(close)) => Ok(ToMux::Close(channel_of(close.channel)?)),
            _ => Err(ProtocolError::new(
                ErrorCode::UnexpectedMessage,
                request_id,
                "the mux takes only MuxOpen, MuxData, MuxEof and MuxClose",
            )),
        }
    }
}

impl MuxProgram {
    /// Its `neno-server` subcommand.
    pub fn subcommand(self) -> Option<&'static str> {
        match self {
            MuxProgram::Bridge => Some("bridge"),
            MuxProgram::Transfer => Some("transfer"),
            MuxProgram::Unspecified => None,
        }
    }
}

/// Whether `id` can be a Release ID, and so a directory name: 1-64
/// characters from `[A-Za-z0-9._+-]`, not starting with `.`.
pub fn is_release_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MuxClose, MuxEof, Ping};

    fn open(channel: u32, release_id: &str, program: i32) -> Envelope {
        Envelope::event(Body::MuxOpen(MuxOpen {
            channel,
            release_id: release_id.to_owned(),
            program,
            storage_quota: 7,
        }))
    }

    #[test]
    fn opens_name_a_known_program_and_a_release_or_none() {
        assert_eq!(
            ToMux::from_envelope(open(3, "", MuxProgram::Bridge as i32)),
            Ok(ToMux::Open {
                channel: 3,
                release_id: None,
                program: MuxProgram::Bridge,
                storage_quota: 7,
            })
        );
        assert_eq!(
            ToMux::from_envelope(open(4, "0.0.1-0.older", MuxProgram::Transfer as i32))
                .map(|open| matches!(open, ToMux::Open { release_id: Some(id), .. } if id == "0.0.1-0.older")),
            Ok(true)
        );
    }

    #[test]
    fn bad_opens_are_refused() {
        for envelope in [
            open(0, "", MuxProgram::Bridge as i32),
            open(1, "", MuxProgram::Unspecified as i32),
            open(1, "", 99),
            open(1, "../../bin", MuxProgram::Bridge as i32),
            open(1, "a/b", MuxProgram::Bridge as i32),
            open(1, ".hidden", MuxProgram::Bridge as i32),
        ] {
            let error = ToMux::from_envelope(envelope).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{error}");
            assert!(!error.is_fatal());
        }
    }

    #[test]
    fn only_the_clients_mux_messages_are_taken() {
        let data = Envelope::event(Body::MuxData(MuxData {
            channel: 2,
            data: b"hi".to_vec(),
            stderr: false,
        }));
        assert_eq!(
            ToMux::from_envelope(data),
            Ok(ToMux::Data {
                channel: 2,
                data: b"hi".to_vec()
            })
        );
        let eof = Envelope::event(Body::MuxEof(MuxEof { channel: 2 }));
        assert_eq!(ToMux::from_envelope(eof), Ok(ToMux::Eof(2)));
        let close = Envelope::event(Body::MuxClose(MuxClose { channel: 2 }));
        assert_eq!(ToMux::from_envelope(close), Ok(ToMux::Close(2)));
        let ping = Envelope::request(5, Body::Ping(Ping {}));
        let error = ToMux::from_envelope(ping).unwrap_err();
        assert_eq!(
            (error.code, error.request_id),
            (ErrorCode::UnexpectedMessage, 5)
        );
    }
}
