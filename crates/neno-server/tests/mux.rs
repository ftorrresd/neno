//! `neno-server mux --stdio` from the outside: its preamble and frames on
//! its standard streams, as the one `ssh` run of a Client carries them,
//! with bridge and transfer channels inside.

mod common;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use common::{Collected, Sandbox, write_executable};
use neno_proto::mux::{MUX_REVISION, PREAMBLE};
use neno_proto::{
    Body, Envelope, ErrorCode, Hello, ListSessions, MuxClose, MuxData, MuxEof, MuxExit, MuxHello,
    MuxOpen, MuxProgram, PROTOCOL_REVISION, read_frame, write_frame,
};

/// A running mux, spoken to frame by frame.
struct RawMux {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    stderr: Collected,
    /// What each channel's program wrote: stdout, stderr.
    received: HashMap<u32, (Vec<u8>, Vec<u8>)>,
    /// How channels ended.
    exits: HashMap<u32, MuxExit>,
    /// The sandbox's home.
    home: std::path::PathBuf,
}

impl RawMux {
    fn start(sandbox: &Sandbox) -> RawMux {
        let mut child = sandbox
            .server()
            .args(["mux", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run neno-server mux");
        RawMux {
            stdin: child.stdin.take(),
            stdout: child.stdout.take().unwrap(),
            stderr: Collected::collect(child.stderr.take().unwrap()),
            child,
            received: HashMap::new(),
            exits: HashMap::new(),
            home: sandbox.home.clone(),
        }
    }

    /// Reads the preamble and the mux's hello.
    fn hello(&mut self) -> MuxHello {
        let mut preamble = vec![0; PREAMBLE.len()];
        self.stdout.read_exact(&mut preamble).unwrap();
        assert_eq!(preamble, PREAMBLE);
        match self.receive().and_then(|envelope| envelope.body) {
            Some(Body::MuxHello(hello)) => hello,
            other => panic!("expected MuxHello, got {other:?}"),
        }
    }

    fn send(&mut self, body: Body) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        write_frame(stdin, &Envelope::event(body)).unwrap();
        stdin.flush().unwrap();
    }

    fn open(&mut self, channel: u32, release_id: &str, program: MuxProgram, quota: u64) {
        self.send(Body::MuxOpen(MuxOpen {
            channel,
            release_id: release_id.to_owned(),
            program: program as i32,
            storage_quota: quota,
        }));
    }

    fn data(&mut self, channel: u32, data: &[u8]) {
        self.send(Body::MuxData(MuxData {
            channel,
            data: data.to_vec(),
            stderr: false,
        }));
    }

    /// The next frame, or `None` once stdout has ended.
    fn receive(&mut self) -> Option<Envelope> {
        read_frame(&mut self.stdout).unwrap_or_else(|error| {
            panic!(
                "the mux wrote something that isn't a frame: {error}; stderr: {}",
                self.stderr.text()
            )
        })
    }

    /// Reads frames, keeping channels' data and exits, until `done` says
    /// so; returns other frames seen.
    fn receive_until(&mut self, mut done: impl FnMut(&RawMux) -> bool) -> Vec<Envelope> {
        let mut other = Vec::new();
        while !done(self) {
            let Some(envelope) = self.receive() else {
                panic!("the mux closed its stdout; stderr: {}", self.stderr.text());
            };
            match envelope.body {
                Some(Body::MuxData(data)) => {
                    let entry = self.received.entry(data.channel).or_default();
                    match data.stderr {
                        false => entry.0.extend(data.data),
                        true => entry.1.extend(data.data),
                    }
                }
                Some(Body::MuxExit(exit)) => {
                    self.exits.insert(exit.channel, exit);
                }
                _ => other.push(envelope),
            }
        }
        other
    }

    /// Reads frames to the end of the stream, keeping channels' data and
    /// exits; returns other frames seen.
    fn receive_until_end(&mut self) -> Vec<Envelope> {
        let mut other = Vec::new();
        while let Some(envelope) = self.receive() {
            match envelope.body {
                Some(Body::MuxExit(exit)) => {
                    self.exits.insert(exit.channel, exit);
                }
                Some(Body::MuxData(_)) => {}
                _ => other.push(envelope),
            }
        }
        other
    }

    fn stdout_of(&self, channel: u32) -> &[u8] {
        self.received.get(&channel).map_or(&[], |(out, _)| out)
    }

    fn stderr_of(&self, channel: u32) -> String {
        let bytes = self.received.get(&channel).map_or(&[][..], |(_, err)| err);
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// Waits for the next whole bridge frame on `channel`'s stdout.
    fn bridge_frame(&mut self, channel: u32, consumed: &mut usize) -> Envelope {
        let mut envelope = None;
        self.receive_until(|mux| {
            let mut rest = &mux.stdout_of(channel)[*consumed..];
            let before = rest.len();
            match read_frame(&mut rest) {
                Ok(Some(frame)) => {
                    *consumed += before - rest.len();
                    envelope = Some(frame);
                    true
                }
                _ => false,
            }
        });
        envelope.unwrap()
    }
}

impl Drop for RawMux {
    /// Ends the stream, as a Client that goes away does, so the mux ends
    /// its channels before the sandbox goes.
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = std::io::copy(&mut self.stdout, &mut std::io::sink());
        let _ = self.child.kill();
        let _ = self.child.wait();
        common::wait_for_channels_to_end(&self.home);
    }
}

fn bridge_frame(body: Body, request_id: u64) -> Vec<u8> {
    neno_proto::encode_frame(&Envelope::request(request_id, body)).unwrap()
}

fn client_hello() -> Hello {
    Hello {
        release_id: "test-client".to_owned(),
        protocol_revision: PROTOCOL_REVISION,
        capabilities: Vec::new(),
        snapshot_format: neno_vt::snapshot_format().to_owned(),
        build_sha256: String::new(),
    }
}

fn own_release(sandbox: &Sandbox) -> String {
    let output = sandbox.run(&["version"]);
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("release-id: ").map(str::to_owned))
        .unwrap()
}

/// Installs a stand-in for Release `id` under the sandbox's install
/// directory: a script that reports its arguments on stderr and echoes
/// its stdin.
fn install_stand_in(sandbox: &Sandbox, id: &str) {
    let dir = sandbox.home.join(".local/share/neno/releases").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    write_executable(
        &dir.join("neno-server"),
        b"#!/bin/sh\necho \"args: $*\" >&2\nexec cat\n",
    );
}

#[test]
fn the_mux_says_hello_with_its_release_and_the_installed_ones() {
    let sandbox = Sandbox::new();
    install_stand_in(&sandbox, "0.0.1-0.other");
    let mut mux = RawMux::start(&sandbox);
    let hello = mux.hello();
    let own = own_release(&sandbox);
    assert_eq!(hello.release_id, own);
    assert_eq!(hello.mux_revision, MUX_REVISION);
    assert_eq!(
        hello.install_root,
        sandbox.home.join(".local/share/neno").to_str().unwrap()
    );
    assert!(hello.installed.contains(&own), "{hello:?}");
    assert!(
        hello.installed.contains(&"0.0.1-0.other".to_owned()),
        "{hello:?}"
    );
}

#[test]
fn a_bridge_channel_speaks_the_bridge_protocol_and_reports_its_exit() {
    let sandbox = Sandbox::new();
    let mut mux = RawMux::start(&sandbox);
    mux.hello();
    mux.open(1, "", MuxProgram::Bridge, 1 << 30);
    mux.data(1, &bridge_frame(Body::Hello(client_hello()), 1));
    let mut consumed = 0;
    let hello = mux.bridge_frame(1, &mut consumed);
    assert!(
        matches!(&hello.body, Some(Body::Hello(hello)) if hello.release_id == own_release(&sandbox)),
        "{hello:?}"
    );
    mux.data(1, &bridge_frame(Body::ListSessions(ListSessions {}), 2));
    let list = mux.bridge_frame(1, &mut consumed);
    assert!(
        matches!(&list.body, Some(Body::SessionList(list)) if list.sessions.is_empty()),
        "{list:?}"
    );
    mux.send(Body::MuxEof(MuxEof { channel: 1 }));
    mux.receive_until(|mux| mux.exits.contains_key(&1));
    let exit = &mux.exits[&1];
    assert_eq!(exit.exit_status, Some(0), "{exit:?}");
    assert!(exit.refused.is_empty());
}

#[test]
fn channels_are_independent_and_name_their_release_and_quota() {
    let sandbox = Sandbox::new();
    install_stand_in(&sandbox, "0.0.1-0.other");
    let mut mux = RawMux::start(&sandbox);
    mux.hello();
    mux.open(1, "0.0.1-0.other", MuxProgram::Transfer, 123);
    mux.open(2, "0.0.1-0.other", MuxProgram::Bridge, 456);
    mux.data(2, b"two\n");
    mux.data(1, b"one\n");
    mux.receive_until(|mux| mux.stdout_of(1) == b"one\n" && mux.stdout_of(2) == b"two\n");
    mux.receive_until(|mux| mux.stderr_of(1).ends_with('\n') && mux.stderr_of(2).ends_with('\n'));
    assert_eq!(
        mux.stderr_of(1),
        "args: transfer --stdio --storage-quota 123\n"
    );
    assert_eq!(
        mux.stderr_of(2),
        "args: bridge --stdio --storage-quota 456\n"
    );
    // Closing one leaves the other working.
    mux.send(Body::MuxClose(MuxClose { channel: 1 }));
    mux.receive_until(|mux| mux.exits.contains_key(&1));
    mux.data(2, b"still here\n");
    mux.receive_until(|mux| mux.stdout_of(2) == b"two\nstill here\n");
    assert!(!mux.exits.contains_key(&2));
}

#[test]
fn a_channel_of_a_release_that_isnt_installed_is_refused() {
    let sandbox = Sandbox::new();
    let mut mux = RawMux::start(&sandbox);
    mux.hello();
    mux.open(5, "0.0.1-0.missing", MuxProgram::Bridge, 1);
    mux.receive_until(|mux| mux.exits.contains_key(&5));
    let exit = &mux.exits[&5];
    assert!(exit.refused.contains("0.0.1-0.missing"), "{exit:?}");
    assert_eq!(exit.exit_status, None);
    // The ID can be opened again once it is closed.
    mux.open(5, "", MuxProgram::Bridge, 1);
    mux.data(5, &bridge_frame(Body::Hello(client_hello()), 1));
    let mut consumed = 0;
    let hello = mux.bridge_frame(5, &mut consumed);
    assert!(matches!(hello.body, Some(Body::Hello(_))), "{hello:?}");
}

#[test]
fn malformed_frames_are_refused_and_an_oversized_one_ends_the_mux() {
    let sandbox = Sandbox::new();
    let mut mux = RawMux::start(&sandbox);
    mux.hello();
    // Not an envelope.
    let stdin = mux.stdin.as_mut().unwrap();
    stdin.write_all(&[0, 0, 0, 2, 0xff, 0xff]).unwrap();
    stdin.flush().unwrap();
    // Not a mux message, and an open for channel 0.
    mux.send(Body::ListSessions(ListSessions {}));
    mux.open(0, "", MuxProgram::Bridge, 1);
    let mut errors = Vec::new();
    while errors.len() < 3 {
        let envelope = mux.receive().expect("the mux is still up");
        if let Some(Body::Error(error)) = envelope.body {
            errors.push(error.code);
        }
    }
    assert_eq!(
        errors,
        [
            ErrorCode::MalformedFrame as i32,
            ErrorCode::UnexpectedMessage as i32,
            ErrorCode::InvalidArgument as i32
        ]
    );
    // A length over the limit: the next frame can't be found.
    let stdin = mux.stdin.as_mut().unwrap();
    stdin.write_all(&u32::MAX.to_be_bytes()).unwrap();
    stdin.flush().unwrap();
    let error = mux.receive().expect("an error first");
    assert!(
        matches!(&error.body, Some(Body::Error(e)) if e.code == ErrorCode::FrameTooLarge as i32),
        "{error:?}"
    );
    assert!(mux.receive().is_none(), "the mux kept going");
    let status = mux.child.wait().unwrap();
    assert!(!status.success());
}

#[test]
fn the_mux_exits_once_the_client_is_gone() {
    let sandbox = Sandbox::new();
    let mut mux = RawMux::start(&sandbox);
    mux.hello();
    mux.open(1, "", MuxProgram::Bridge, 1);
    drop(mux.stdin.take());
    while mux.receive().is_some() {}
    let status = mux.child.wait().unwrap();
    assert!(status.success(), "{status:?}; {}", mux.stderr.text());
}

#[test]
fn opens_the_mux_cant_run_are_answered_with_their_exit() {
    let sandbox = Sandbox::new();
    let mut mux = RawMux::start(&sandbox);
    mux.hello();
    mux.open(3, "../../bin", MuxProgram::Bridge, 1);
    mux.send(Body::MuxOpen(MuxOpen {
        channel: 4,
        release_id: String::new(),
        program: 99,
        storage_quota: 1,
    }));
    mux.receive_until(|mux| mux.exits.contains_key(&3) && mux.exits.contains_key(&4));
    for channel in [3, 4] {
        let exit = &mux.exits[&channel];
        assert!(!exit.refused.is_empty(), "{exit:?}");
        assert_eq!(exit.exit_status, None);
    }
}

#[test]
fn an_open_of_a_channel_still_open_ends_the_stream() {
    let sandbox = Sandbox::new();
    let mut mux = RawMux::start(&sandbox);
    mux.hello();
    mux.open(1, "", MuxProgram::Bridge, 1);
    mux.open(1, "", MuxProgram::Transfer, 1);
    let other = mux.receive_until_end();
    assert!(
        other.iter().any(|envelope| matches!(
            &envelope.body,
            Some(Body::Error(e)) if e.code == ErrorCode::InvalidArgument as i32
        )),
        "{other:?}"
    );
    let status = mux.child.wait().unwrap();
    assert!(!status.success());
}
