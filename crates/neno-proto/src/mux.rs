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
//!    (`refused`: an unknown program, a Release ID that isn't one, a
//!    Release that isn't installed). Nothing of the
//!    channel follows, and its ID may be opened again.
//!
//! An open the mux can't run (an unknown program, a Release ID that isn't
//! one, a Release that isn't installed) is answered with its `MuxExit`
//! saying why, so a Client never waits on a channel. A frame that can't
//! be used and names no channel the mux could answer for (not an envelope,
//! not a mux message, channel 0) is answered with an [`crate::Error`] and
//! dropped; the Client, which never sends such a frame on purpose, ends
//! the stream when it gets one, failing every channel. An open of a
//! channel that is still open, and a length prefix over the limit, end the
//! stream. When the Client's side of the stream ends, the mux ends every
//! program's stdin, waits briefly for them, and exits.
//!
//! # Flow control
//!
//! Revision 1 has none of its own: each side queues a channel's data until
//! the program (or the Client's reader) takes it. The bridge protocol bounds
//! what is in flight (a Transfer's window, a worker that drops an attacher
//! that falls behind). Per-channel credit is a later revision's.

use std::fmt;
use std::num::NonZeroU32;

use crate::{Body, Envelope, ErrorCode, MuxData, MuxOpen, MuxProgram, ProtocolError};

/// The mux protocol revision this Release speaks.
pub const MUX_REVISION: u32 = 1;

/// The line the mux writes before its first frame.
pub const PREAMBLE: &[u8] = b"neno-mux\n";

/// The most bytes the Client skips before [`PREAMBLE`].
pub const MAX_NOISE: usize = 64 * 1024;

/// The most bytes a sender puts in one [`MuxData`].
pub const MAX_MUX_DATA: usize = 64 * 1024;

/// A channel's ID: never zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelId(NonZeroU32);

impl ChannelId {
    /// The ID `id` on the wire, unless it is 0.
    pub fn new(id: u32) -> Option<ChannelId> {
        NonZeroU32::new(id).map(ChannelId)
    }

    /// The ID on the wire.
    pub fn get(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for ChannelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A program a mux channel runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    /// `bridge --stdio`.
    Bridge,
    /// `transfer --stdio`.
    Transfer,
}

impl Program {
    /// Its `neno-server` subcommand.
    pub fn subcommand(self) -> &'static str {
        match self {
            Program::Bridge => "bridge",
            Program::Transfer => "transfer",
        }
    }

    /// Its value on the wire.
    pub fn wire(self) -> MuxProgram {
        match self {
            Program::Bridge => MuxProgram::Bridge,
            Program::Transfer => MuxProgram::Transfer,
        }
    }
}

/// A frame the Client sent the mux, checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToMux {
    /// Start a program on a channel.
    Open {
        /// The channel.
        channel: ChannelId,
        /// The Release; `None` for the mux's own.
        release_id: Option<String>,
        /// What to run.
        program: Program,
        /// Its storage quota.
        storage_quota: u64,
    },
    /// An open the mux can't run: answer it with a `MuxExit` saying why.
    Refused {
        /// The channel.
        channel: ChannelId,
        /// Why.
        reason: String,
    },
    /// Bytes for a channel's stdin.
    Data {
        /// The channel.
        channel: ChannelId,
        /// The bytes.
        data: Vec<u8>,
    },
    /// End a channel's stdin.
    Eof(ChannelId),
    /// The Client is done with a channel.
    Close(ChannelId),
}

impl ToMux {
    /// Checks a decoded envelope from the Client. An open names a known
    /// program and either no Release or a Release ID (which can only be a
    /// directory name), or it is [`ToMux::Refused`]. A frame that isn't a
    /// mux message from the Client, or names channel 0, is an error.
    pub fn from_envelope(envelope: Envelope) -> Result<ToMux, ProtocolError> {
        let request_id = envelope.request_id;
        let channel_of = |channel: u32| {
            ChannelId::new(channel).ok_or_else(|| {
                ProtocolError::new(
                    ErrorCode::InvalidArgument,
                    request_id,
                    "channel 0 doesn't exist: channel IDs start at 1",
                )
            })
        };
        match envelope.body {
            Some(Body::MuxOpen(MuxOpen {
                channel,
                release_id,
                program,
                storage_quota,
            })) => {
                let channel = channel_of(channel)?;
                let refused = |reason: String| Ok(ToMux::Refused { channel, reason });
                let program = match MuxProgram::try_from(program) {
                    Ok(MuxProgram::Bridge) => Program::Bridge,
                    Ok(MuxProgram::Transfer) => Program::Transfer,
                    _ => {
                        return refused(format!(
                            "this neno-server mux runs only bridge and transfer, not program {program}"
                        ));
                    }
                };
                let release_id = match release_id.as_str() {
                    "" => None,
                    id if crate::release::is_release_id(id) => Some(release_id),
                    id => return refused(format!("{id:?} is not a Release ID")),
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

/// A signal's name without `SIG`, as SSH names it (`KILL`), or its number
/// when it isn't a common one: [`crate::MuxExit::signal`].
pub fn signal_name(signal: i32) -> String {
    let name = match signal {
        1 => "HUP",
        2 => "INT",
        3 => "QUIT",
        4 => "ILL",
        6 => "ABRT",
        8 => "FPE",
        9 => "KILL",
        10 => "USR1",
        11 => "SEGV",
        12 => "USR2",
        13 => "PIPE",
        14 => "ALRM",
        15 => "TERM",
        _ => return signal.to_string(),
    };
    name.to_owned()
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

    fn id(channel: u32) -> ChannelId {
        ChannelId::new(channel).unwrap()
    }

    #[test]
    fn opens_name_a_known_program_and_a_release_or_none() {
        assert_eq!(
            ToMux::from_envelope(open(3, "", MuxProgram::Bridge as i32)),
            Ok(ToMux::Open {
                channel: id(3),
                release_id: None,
                program: Program::Bridge,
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
    fn opens_the_mux_cant_run_are_refused_on_their_channel() {
        for envelope in [
            open(1, "", MuxProgram::Unspecified as i32),
            open(1, "", 99),
            open(1, "../../bin", MuxProgram::Bridge as i32),
            open(1, "a/b", MuxProgram::Bridge as i32),
            open(1, ".hidden", MuxProgram::Bridge as i32),
        ] {
            let refused = ToMux::from_envelope(envelope);
            assert!(
                matches!(&refused, Ok(ToMux::Refused { channel, reason }) if *channel == id(1) && !reason.is_empty()),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn channel_0_is_an_error() {
        let error = ToMux::from_envelope(open(0, "", MuxProgram::Bridge as i32)).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{error}");
        assert!(!error.is_fatal());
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
                channel: id(2),
                data: b"hi".to_vec()
            })
        );
        let eof = Envelope::event(Body::MuxEof(MuxEof { channel: 2 }));
        assert_eq!(ToMux::from_envelope(eof), Ok(ToMux::Eof(id(2))));
        let close = Envelope::event(Body::MuxClose(MuxClose { channel: 2 }));
        assert_eq!(ToMux::from_envelope(close), Ok(ToMux::Close(id(2))));
        let ping = Envelope::request(5, Body::Ping(Ping {}));
        let error = ToMux::from_envelope(ping).unwrap_err();
        assert_eq!(
            (error.code, error.request_id),
            (ErrorCode::UnexpectedMessage, 5)
        );
    }
}
