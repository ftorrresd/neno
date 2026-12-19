//! The SSH connection as [`HostChannels`]: one exec channel per command,
//! run by the remote account's login shell.

use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf, Sig};

use super::client::{SshConnection, SshError};
use crate::channel::{
    BoxFuture, Channel, ChannelError, ChannelEvent, ChannelInput, ChannelOutput, Command,
    HostChannels,
};

impl HostChannels for SshConnection {
    fn open<'a>(&'a self, command: &'a Command) -> BoxFuture<'a, Result<Channel, ChannelError>> {
        Box::pin(async move {
            let line = command.shell_line()?;
            let channel = self.open_session_channel().await.map_err(ssh_error)?;
            channel
                .exec(true, line)
                .await
                .map_err(|error| ssh_error(error.into()))?;
            let (read_half, write_half) = channel.split();
            Ok(Channel {
                input: Box::new(Input(write_half)),
                output: Box::new(Output(read_half)),
            })
        })
    }

    fn shut_down(&self) {
        SshConnection::shut_down(self);
    }

    fn is_closed(&self) -> bool {
        SshConnection::is_closed(self)
    }
}

fn ssh_error(error: SshError) -> ChannelError {
    ChannelError::new(error.to_string())
}

struct Input(ChannelWriteHalf<Msg>);

impl ChannelInput for Input {
    fn write<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), ChannelError>> {
        Box::pin(async move {
            self.0
                .data(data)
                .await
                .map_err(|error| ssh_error(error.into()))
        })
    }

    fn finish(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _ = self.0.eof().await;
        })
    }

    fn close(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _ = self.0.eof().await;
            let _ = self.0.close().await;
        })
    }
}

/// Dropping it lets russh's connection task stop waiting for the channel.
struct Output(ChannelReadHalf);

impl ChannelOutput for Output {
    fn next(&mut self) -> BoxFuture<'_, Option<ChannelEvent>> {
        Box::pin(async move {
            loop {
                return Some(match self.0.wait().await? {
                    ChannelMsg::Data { data } => ChannelEvent::Stdout(data.to_vec()),
                    ChannelMsg::ExtendedData { data, ext: 1 } => {
                        ChannelEvent::Stderr(data.to_vec())
                    }
                    ChannelMsg::ExitStatus { exit_status } => ChannelEvent::Exited(exit_status),
                    ChannelMsg::ExitSignal { signal_name, .. } => {
                        ChannelEvent::Killed(signal(signal_name))
                    }
                    ChannelMsg::Failure => ChannelEvent::Refused,
                    ChannelMsg::Close => return None,
                    _ => continue,
                });
            }
        })
    }
}

/// The signal's name as SSH sends it, without `SIG` (`KILL`).
fn signal(sig: Sig) -> String {
    let name = match sig {
        Sig::ABRT => "ABRT",
        Sig::ALRM => "ALRM",
        Sig::FPE => "FPE",
        Sig::HUP => "HUP",
        Sig::ILL => "ILL",
        Sig::INT => "INT",
        Sig::KILL => "KILL",
        Sig::PIPE => "PIPE",
        Sig::QUIT => "QUIT",
        Sig::SEGV => "SEGV",
        Sig::TERM => "TERM",
        Sig::USR1 => "USR1",
        Sig::Custom(name) => return name,
    };
    name.to_owned()
}
