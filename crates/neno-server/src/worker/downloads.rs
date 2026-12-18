//! Files to and from where the shell is: the attachers hear the directory
//! the shell's integration reports at each prompt ([`WorkingDirectory`]),
//! which a Client uploads into on Shift+drop; and `neno get` asks the
//! attacher in Control to download files ([`SendToClient`] in,
//! [`DownloadRequest`] out). Only an attacher that said it takes download
//! requests in its `Hello` is asked; without one, `neno get` is refused
//! with [`ErrorCode::NoClient`].

use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use neno_proto::capability::DOWNLOAD_REQUESTS;
use neno_proto::{
    Body, DownloadRequest, Envelope, ErrorCode, MAX_SEND_PATHS, ProtocolError, SendToClient,
    SentToClient, WorkingDirectory,
};

use super::SessionState;
use super::clients::ClientId;

impl SessionState {
    /// Tells a connection that just attached where the shell is, if its
    /// integration has said.
    pub(super) fn tell_working_directory(&mut self, id: ClientId) {
        if let Some(cwd) = &self.shell_cwd {
            let event = working_directory(cwd);
            self.clients.send(id, event);
        }
    }

    /// The shell's integration reported its working directory at a prompt:
    /// every attacher hears of a new one.
    pub(super) fn shell_reported_cwd(&mut self, cwd: &Path) {
        if self.shell_cwd.as_deref() == Some(cwd) {
            return;
        }
        self.shell_cwd = Some(cwd.to_owned());
        self.clients.broadcast_except(working_directory(cwd), &[]);
    }

    /// `neno get`: passes the files on to the attacher in Control.
    pub(super) fn send_to_client(
        &mut self,
        id: ClientId,
        request_id: u64,
        send: &SendToClient,
    ) -> Result<(), ProtocolError> {
        let invalid = |message: &str| {
            ProtocolError::new(ErrorCode::InvalidArgument, request_id, message.to_owned())
        };
        if send.paths.is_empty() || send.paths.len() > MAX_SEND_PATHS {
            return Err(invalid("name between 1 and 256 files"));
        }
        let absolute = |path: &Vec<u8>| path.first() == Some(&b'/') && !path.contains(&0);
        if !send.paths.iter().all(absolute) {
            return Err(invalid("every path must be absolute"));
        }
        let Some((holder, name)) = self.clients.control_with(DOWNLOAD_REQUESTS) else {
            return Err(ProtocolError::new(
                ErrorCode::NoClient,
                request_id,
                "no neno window shows this Session",
            ));
        };
        self.clients.send(
            holder,
            Envelope::event(Body::DownloadRequest(DownloadRequest {
                paths: send.paths.clone(),
            })),
        );
        self.clients.send(
            id,
            Envelope::request(
                request_id,
                Body::SentToClient(SentToClient { client_name: name }),
            ),
        );
        Ok(())
    }
}

fn working_directory(cwd: &Path) -> Envelope {
    Envelope::event(Body::WorkingDirectory(WorkingDirectory {
        cwd: cwd.as_os_str().as_bytes().to_vec(),
    }))
}
