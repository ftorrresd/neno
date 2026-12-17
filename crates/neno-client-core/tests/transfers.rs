//! Transfers and Drops on the container Hosts through the client core's
//! Transfer API (Seam 1): `neno-server transfer` on its own SSH channel,
//! files verified on arrival, no silent overwrite, resume after the
//! transfer process dies, and typing latency measured while a large
//! Transfer runs.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh-keygen`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neno_client_core::bridge::{
    AttachOptions, AttachedSession, BridgeOptions, ClientIdentity, ConnectOptions, Connected,
    NewSession, SessionEvent, connect,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, LocalAccount, NewHostKey, Prompter, SshConfig,
};
use neno_client_core::transfer::{
    Download, IfExists, RemoteDestination, Transfer, TransferErrorKind, TransferOptions,
    TransferState, TransferStatus, Transfers, Upload, UploadSource,
};
use neno_test_hosts::{Distro, Host, TEST_USER};
use sha2::{Digest, Sha256};

const TIMEOUT: Duration = Duration::from_secs(60);

/// Trusts every host key; asks nothing else.
struct Trusting;

impl Prompter for Trusting {
    fn confirm_new_host_key<'a>(&'a self, _key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Trust })
    }
}

/// A started Host, and a home directory whose `~/.ssh/config` names it
/// `lab` with a key it accepts.
struct Fixture {
    host: Host,
    home: tempfile::TempDir,
}

impl Fixture {
    fn start(distro: Distro) -> Option<Fixture> {
        if !neno_test_hosts::enabled() {
            eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
            return None;
        }
        let host = Host::start(distro).expect("start the Host");
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let key = ssh.join("id_lab");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        host.authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        std::fs::write(
            ssh.join("config"),
            format!(
                "Host lab\n    HostName 127.0.0.1\n    Port {}\n    User {TEST_USER}\n\
                 \x20   IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n    IdentityAgent none\n",
                host.ssh_addr().port()
            ),
        )
        .unwrap();
        Some(Fixture { host, home })
    }

    async fn connect(&self) -> Connected {
        let options = ConnectOptions {
            ssh_config: SshConfig {
                path: self.home.path().join(".ssh/config"),
                local: LocalAccount {
                    user: "alice".to_owned(),
                    home: self.home.path().to_owned(),
                    uid: 1000,
                    host_name: "desk.example.org".to_owned(),
                },
                neno_known_hosts: self.home.path().join("neno/known_hosts"),
            },
            release: release_under_test(),
            install: InstallOptions::default(),
            bridge: BridgeOptions {
                client: ClientIdentity::new("desk"),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            },
        };
        connect(&ConfigHost::alias("lab"), Arc::new(Trusting), &options)
            .await
            .expect("connect")
    }

    /// Runs a shell script on the Host as `user` and returns its stdout.
    fn sh(&self, user: &str, script: &str) -> String {
        let output = self.host.exec(user, &["sh", "-c", script]).expect("exec");
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// The SHA-256 (hex) of a file on the Host.
    fn remote_sha256(&self, path: &str) -> String {
        self.sh(TEST_USER, &format!("sha256sum {path}"))
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned()
    }

    /// Kills every `neno-server transfer` process on the Host, as a dropped
    /// link or a crash would end it.
    fn kill_transfer_processes(&self) {
        self.sh(
            "root",
            "for p in /proc/[0-9]*; do pid=${p#/proc/}; [ \"$pid\" = \"$$\" ] && continue; \
               c=$(tr '\\0' ' ' < $p/cmdline 2>/dev/null); \
               case \"$c\" in *'neno-server transfer --stdio'*) kill -9 $pid;; esac; \
             done; true",
        );
    }
}

/// The static neno-server from `NENO_SERVER_BIN`, with the Release ID it
/// reports itself.
fn release_under_test() -> ServerRelease {
    let path = neno_test_hosts::server_bin();
    let output = Command::new(&path).arg("version").output().expect("run it");
    let identity = String::from_utf8(output.stdout).unwrap();
    let release_id = identity
        .lines()
        .find_map(|line| line.strip_prefix("release-id: "))
        .expect("a release-id line")
        .to_owned();
    ServerRelease::from_binary(release_id, std::fs::read(&path).unwrap()).expect("a Release")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// Writes `len` bytes that differ from MiB to MiB; returns their SHA-256.
fn write_content(path: &Path, len: usize) -> String {
    let mut block = vec![0u8; 1024 * 1024];
    let mut state: u32 = 0x9e37_79b9;
    for byte in block.iter_mut() {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *byte = state as u8;
    }
    let mut file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut hasher = Sha256::new();
    let mut written = 0;
    let mut n: u64 = 0;
    while written < len {
        block[..8].copy_from_slice(&n.to_be_bytes());
        let take = block.len().min(len - written);
        file.write_all(&block[..take]).unwrap();
        hasher.update(&block[..take]);
        written += take;
        n += 1;
    }
    file.flush().unwrap();
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn file_sha256(path: &Path) -> String {
    use std::io::Read;
    let mut file = std::fs::File::open(path).unwrap();
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        match file.read(&mut buf).unwrap() {
            0 => return hex(&hasher.finalize()),
            n => hasher.update(&buf[..n]),
        }
    }
}

async fn settled(transfer: &mut Transfer) -> TransferStatus {
    tokio::time::timeout(TIMEOUT * 4, transfer.settled())
        .await
        .unwrap_or_else(|_| panic!("never settled: {:?}", transfer.status()))
}

fn finished_path(status: &TransferStatus) -> PathBuf {
    match &status.state {
        TransferState::Finished { path } => path.clone(),
        other => panic!("not finished: {other:?}"),
    }
}

/// Waits until at least `bytes` of the Transfer are done.
async fn wait_for_progress(transfer: &mut Transfer, bytes: u64) {
    let reached = tokio::time::timeout(TIMEOUT, async {
        loop {
            let status = transfer.status();
            if status.done >= bytes || status.state.is_settled() {
                return status;
            }
            transfer.changed().await;
        }
    })
    .await
    .expect("no progress");
    assert!(reached.done >= bytes, "{reached:?}");
}

fn upload(source: &Path, to: &str) -> Upload {
    Upload {
        source: UploadSource::File(source.to_owned()),
        destination: RemoteDestination::Path(to.into()),
        if_exists: IfExists::Refuse,
    }
}

/// On every distribution: upload and download verified files, refuse to
/// overwrite until told, resume after the transfer process dies, and drop
/// a file into a Session's Drops folder.
fn transfers_through_neno_server(distro: Distro) {
    let Some(fixture) = Fixture::start(distro) else {
        return;
    };
    runtime().block_on(async {
        let Connected { bridge, .. } = fixture.connect().await;
        assert!(bridge.server().has(neno_proto::capability::TRANSFER));
        let transfers = Transfers::new(
            bridge.launcher().clone(),
            TransferOptions {
                // Small, so the copy can be caught midway.
                window: 256 * 1024,
                request_timeout: TIMEOUT,
                ..TransferOptions::default()
            },
        );
        let local = tempfile::tempdir().unwrap();
        let source = local.path().join("data.bin");
        // Big enough that killing the transfer process lands midway.
        let digest = write_content(&source, 256 * 1024 * 1024 + 123);

        // An upload, interrupted midway by the transfer process dying, and
        // resumed.
        let mut up = transfers.upload(upload(&source, "~"));
        wait_for_progress(&mut up, 8 * 1024 * 1024).await;
        fixture.kill_transfer_processes();
        let status = settled(&mut up).await;
        assert!(
            matches!(status.state, TransferState::Interrupted { .. }),
            "{status:?}"
        );
        assert!(transfers.retry(up.id(), None));
        let status = settled(&mut up).await;
        let remote = finished_path(&status);
        assert_eq!(remote, Path::new("/home/neno-test/data.bin"));
        assert!(status.resumed_from >= 8 * 1024 * 1024, "{status:?}");
        assert_eq!(fixture.remote_sha256("~/data.bin"), digest);
        assert_eq!(fixture.sh(TEST_USER, "stat -c %a ~/data.bin").trim(), "600");
        assert_eq!(
            fixture
                .sh(TEST_USER, "ls -A ~ | grep -c neno-transfer || true")
                .trim(),
            "0"
        );

        // Nothing is overwritten until the user decides.
        let notes = local.path().join("notes.txt");
        std::fs::write(&notes, "first").unwrap();
        finished_path(&settled(&mut transfers.upload(upload(&notes, "~"))).await);
        std::fs::write(&notes, "second").unwrap();
        let mut again = transfers.upload(upload(&notes, "notes.txt"));
        let status = settled(&mut again).await;
        match &status.state {
            TransferState::Failed(error) => assert_eq!(error.kind(), TransferErrorKind::Exists),
            other => panic!("overwrote: {other:?}"),
        }
        assert!(transfers.retry(again.id(), Some(IfExists::KeepBoth)));
        let kept = finished_path(&settled(&mut again).await);
        assert_eq!(kept, Path::new("/home/neno-test/notes-1.txt"));
        assert_eq!(
            fixture.sh(TEST_USER, "cat ~/notes.txt ~/notes-1.txt"),
            "firstsecond"
        );

        // A download, interrupted and resumed, arrives whole.
        let back = local.path().join("back");
        std::fs::create_dir(&back).unwrap();
        let mut down = transfers.download(Download {
            source: "~/data.bin".into(),
            destination: back.clone(),
            if_exists: IfExists::Refuse,
        });
        wait_for_progress(&mut down, 8 * 1024 * 1024).await;
        fixture.kill_transfer_processes();
        let status = settled(&mut down).await;
        assert!(
            matches!(status.state, TransferState::Interrupted { .. }),
            "{status:?}"
        );
        assert!(transfers.retry(down.id(), None));
        let status = settled(&mut down).await;
        let path = finished_path(&status);
        assert!(status.resumed_from >= 8 * 1024 * 1024, "{status:?}");
        assert_eq!(path, back.join("data.bin"));
        assert_eq!(file_sha256(&path), digest);

        // A Drop goes to its Session's private folder in the cache.
        let session = bridge
            .create_session(&NewSession::default())
            .await
            .expect("create a Session");
        let mut dropped = transfers.upload(Upload {
            source: UploadSource::Bytes {
                name: "shot.png".to_owned(),
                data: b"not really a PNG".to_vec().into(),
            },
            destination: RemoteDestination::Drops {
                session_id: session.session_id.clone(),
            },
            if_exists: IfExists::KeepBoth,
        });
        let path = finished_path(&settled(&mut dropped).await);
        let shown = path.display().to_string();
        assert!(
            shown.starts_with("/home/neno-test/.cache/neno/machines/"),
            "{shown}"
        );
        assert!(
            shown.ends_with(&format!("/drops/{}/shot.png", session.session_id)),
            "{shown}"
        );
        assert_eq!(
            fixture.sh(TEST_USER, &format!("cat '{shown}'")),
            "not really a PNG"
        );
        assert_eq!(
            fixture
                .sh(
                    TEST_USER,
                    &format!("stat -c %a '{shown}' \"$(dirname '{shown}')\"")
                )
                .split_whitespace()
                .collect::<Vec<_>>(),
            ["600", "700"]
        );
        bridge.terminate_session(&session.session_id).await.unwrap();
    });
}

#[test]
fn transfers_through_neno_server_on_almalinux_8() {
    transfers_through_neno_server(Distro::AlmaLinux8);
}

#[test]
fn transfers_through_neno_server_on_almalinux_9() {
    transfers_through_neno_server(Distro::AlmaLinux9);
}

#[test]
fn transfers_through_neno_server_on_ubuntu_20_04() {
    transfers_through_neno_server(Distro::Ubuntu2004);
}

#[test]
fn transfers_through_neno_server_on_ubuntu_24_04() {
    transfers_through_neno_server(Distro::Ubuntu2404);
}

#[test]
fn transfers_through_neno_server_on_debian_11() {
    transfers_through_neno_server(Distro::Debian11);
}

#[test]
fn transfers_through_neno_server_on_centos_7() {
    transfers_through_neno_server(Distro::CentOS7);
}

/// Echo round trips (keystroke to its echo in the replica), in
/// milliseconds, taken while `keep_going` holds, at most `max` of them.
async fn echo_round_trips(
    session: &mut AttachedSession,
    max: usize,
    keep_going: impl Fn() -> bool,
) -> Vec<f64> {
    let mut samples = Vec::new();
    while samples.len() < max && keep_going() {
        tokio::time::sleep(Duration::from_millis(10)).await;
        while session.try_next_event().is_some() {}
        let start = Instant::now();
        session.input(b"x".to_vec()).expect("type");
        let echoed = tokio::time::timeout(TIMEOUT, async {
            loop {
                match session.next_event().await {
                    Some(SessionEvent::Output) => return,
                    Some(_) => {}
                    None => panic!("the Session went away"),
                }
            }
        })
        .await;
        assert!(echoed.is_ok(), "no echo");
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples
}

fn percentile(samples: &[f64], p: f64) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = ((p / 100.0) * (sorted.len() - 1) as f64).round() as usize;
    sorted[rank]
}

fn summary(samples: &[f64]) -> String {
    format!(
        "n={} p50={:.2} ms p95={:.2} ms max={:.2} ms",
        samples.len(),
        percentile(samples, 50.0),
        percentile(samples, 95.0),
        percentile(samples, 100.0)
    )
}

/// The spec's input budget: local input-to-PTY overhead, p95, 10 ms.
const INPUT_BUDGET_MS: f64 = 10.0;

/// Typing into a Session while a large upload and then a large download
/// run on the same SSH connection: the Transfer must add no more than the
/// input budget to a keystroke's p95 round trip (keystroke to echo in the
/// replica, over the container's localhost link).
#[test]
fn typing_stays_responsive_during_a_large_transfer_on_almalinux_9() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9) else {
        return;
    };
    runtime().block_on(async {
        let Connected { bridge, .. } = fixture.connect().await;
        let created = bridge
            .create_session(&NewSession::default())
            .await
            .expect("create a Session");
        let mut session = bridge
            .attach(
                &created.session_id,
                AttachOptions {
                    cols: 80,
                    rows: 24,
                    ..AttachOptions::default()
                },
            )
            .await
            .expect("attach");
        // The line discipline echoes each keystroke; nothing else writes.
        session.input(b"exec cat > /dev/null\n".to_vec()).unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;

        let idle = echo_round_trips(&mut session, 200, || true).await;

        let local = tempfile::tempdir().unwrap();
        let source = local.path().join("big.bin");
        let digest = write_content(&source, 512 * 1024 * 1024);
        let transfers = Transfers::new(
            bridge.launcher().clone(),
            TransferOptions {
                request_timeout: TIMEOUT,
                ..TransferOptions::default()
            },
        );
        let mut up = transfers.upload(upload(&source, "~"));
        wait_for_progress(&mut up, 1024 * 1024).await;
        let running = up.clone();
        let during_upload = echo_round_trips(&mut session, 1000, || {
            running.status().state == TransferState::Running
        })
        .await;
        let status = settled(&mut up).await;
        finished_path(&status);
        let size = status.size.unwrap();

        let back = local.path().join("back");
        std::fs::create_dir(&back).unwrap();
        let mut down = transfers.download(Download {
            source: "big.bin".into(),
            destination: back.clone(),
            if_exists: IfExists::Refuse,
        });
        wait_for_progress(&mut down, 1024 * 1024).await;
        let running = down.clone();
        let during_download = echo_round_trips(&mut session, 1000, || {
            running.status().state == TransferState::Running
        })
        .await;
        let status = settled(&mut down).await;
        assert_eq!(file_sha256(&finished_path(&status)), digest);

        eprintln!(
            "echo round trip, idle:            {}\n\
             echo round trip, during upload:   {}\n\
             echo round trip, during download: {}\n\
             ({size} bytes each way, window {} KiB)",
            summary(&idle),
            summary(&during_upload),
            summary(&during_download),
            neno_client_core::transfer::DEFAULT_WINDOW / 1024,
        );
        assert!(
            during_upload.len() >= 20,
            "the upload was too quick to measure"
        );
        assert!(
            during_download.len() >= 20,
            "the download was too quick to measure"
        );
        let baseline = percentile(&idle, 95.0);
        for (what, samples) in [("upload", &during_upload), ("download", &during_download)] {
            let p95 = percentile(samples, 95.0);
            assert!(
                p95 - baseline <= INPUT_BUDGET_MS,
                "during the {what}, keystrokes' p95 round trip is {p95:.2} ms, \
                 {:.2} ms over the idle {baseline:.2} ms (budget {INPUT_BUDGET_MS} ms)",
                p95 - baseline
            );
        }
    });
}
