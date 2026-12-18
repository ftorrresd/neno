//! The client core's Transfer API (`neno_client_core::transfer`) driving
//! real `neno-server transfer` processes, started locally in a sandbox
//! instead of over SSH. The container tests in neno-client-core run the
//! same API over SSH; these run in every `cargo test`.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{Sandbox, TIMEOUT, kill};
use neno_client_core::bridge::Launcher;
use neno_client_core::transfer::{
    Direction, Download, IfExists, RemoteDestination, Transfer, TransferErrorKind, TransferOptions,
    TransferState, TransferStatus, Transfers, Upload, UploadSource,
};

fn launcher(sandbox: &Sandbox) -> Launcher {
    Launcher::Local {
        program: common::server_bin().into(),
        env: sandbox
            .env()
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    }
}

fn transfers(sandbox: &Sandbox) -> Transfers {
    transfers_with(sandbox, TransferOptions::default())
}

fn transfers_with(sandbox: &Sandbox, options: TransferOptions) -> Transfers {
    Transfers::new(
        launcher(sandbox),
        TransferOptions {
            request_timeout: TIMEOUT,
            ..options
        },
    )
}

/// Bytes that aren't all alike.
fn content(len: usize) -> Vec<u8> {
    let mut state: u32 = 0x9e37_79b9;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

/// A directory standing for the Client's computer.
fn local_dir(sandbox: &Sandbox) -> PathBuf {
    let dir = sandbox.root.join("local");
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn upload_file(source: &Path, to: &Path) -> Upload {
    Upload {
        source: UploadSource::File(source.to_owned()),
        destination: RemoteDestination::Path(to.to_owned()),
        if_exists: IfExists::Refuse,
    }
}

fn download(source: &Path, to: &Path) -> Download {
    Download {
        source: source.to_owned(),
        destination: to.to_owned(),
        if_exists: IfExists::Refuse,
    }
}

async fn settled(transfer: &mut Transfer) -> TransferStatus {
    tokio::time::timeout(TIMEOUT, transfer.settled())
        .await
        .unwrap_or_else(|_| panic!("never settled: {:?}", transfer.status()))
}

fn finished_path(status: &TransferStatus) -> PathBuf {
    match &status.state {
        TransferState::Finished { path } => path.clone(),
        other => panic!("not finished: {other:?}"),
    }
}

fn failed_kind(status: &TransferStatus) -> TransferErrorKind {
    match &status.state {
        TransferState::Failed(error) => error.kind(),
        other => panic!("didn't fail: {other:?}"),
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Partial files left in `dir`.
fn partials(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
        .filter(|name| name.starts_with(".neno-transfer-"))
        .collect()
}

/// The sandbox's `neno-server transfer` processes.
fn transfer_pids(sandbox: &Sandbox) -> Vec<u32> {
    let home = format!("HOME={}", sandbox.home.display());
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let cmdline = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let environ = fs::read(format!("/proc/{pid}/environ")).ok()?;
            let is_transfer = cmdline.split(|&b| b == 0).any(|arg| arg == b"transfer");
            let ours = environ.split(|&b| b == 0).any(|var| var == home.as_bytes());
            (is_transfer && ours).then_some(pid)
        })
        .collect()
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

#[tokio::test]
async fn files_go_up_and_come_back_verified_with_progress() {
    let sandbox = Sandbox::new();
    let local = local_dir(&sandbox);
    let data = content(3 * 1024 * 1024 + 17);
    let source = local.as_path().join("data.bin");
    fs::write(&source, &data).unwrap();
    fs::create_dir(sandbox.home.join("work")).unwrap();
    let transfers = transfers(&sandbox);

    let mut up = transfers.upload(upload_file(&source, Path::new("work")));
    let mut seen = Vec::new();
    while !up.status().state.is_settled() {
        seen.push(up.changed().await);
    }
    let status = up.status();
    let remote = finished_path(&status);
    assert_eq!(remote, sandbox.home.join("work/data.bin"));
    assert_eq!(fs::read(&remote).unwrap(), data);
    assert_eq!(mode(&remote), 0o600);
    assert_eq!(status.direction, Direction::Upload);
    assert_eq!(status.name, "data.bin");
    assert_eq!(status.size, Some(data.len() as u64));
    assert_eq!(status.done, data.len() as u64);
    assert!(
        seen.iter()
            .any(|s| s.state == TransferState::Running && s.done > 0 && s.done < data.len() as u64),
        "progress was reported on the way: {seen:?}"
    );

    let back = local.as_path().join("back");
    fs::create_dir(&back).unwrap();
    let mut down = transfers.download(download(Path::new("~/work/data.bin"), &back));
    let status = settled(&mut down).await;
    let path = finished_path(&status);
    assert_eq!(path, back.join("data.bin"));
    assert_eq!(fs::read(&path).unwrap(), data);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(status.direction, Direction::Download);
    assert!(partials(&back).is_empty());
    assert!(partials(&sandbox.home.join("work")).is_empty());
    assert_eq!(transfers.list().len(), 2);
}

#[tokio::test]
async fn a_drop_lands_in_its_session_s_folder() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let transfers = transfers(&sandbox);
    let image: Arc<[u8]> = content(50_000).into();
    let drop = |name: &str| Upload {
        source: UploadSource::Bytes {
            name: name.to_owned(),
            data: image.clone(),
        },
        destination: RemoteDestination::Drops {
            session_id: session.clone(),
        },
        if_exists: IfExists::KeepBoth,
    };

    let first = finished_path(&settled(&mut transfers.upload(drop("shot.png"))).await);
    let second = finished_path(&settled(&mut transfers.upload(drop("shot.png"))).await);
    assert!(
        first.ends_with(format!("drops/{session}/shot.png")),
        "{first:?}"
    );
    assert!(first.starts_with(&sandbox.cache_home), "{first:?}");
    assert_eq!(second, first.with_file_name("shot-1.png"));
    assert_eq!(&fs::read(&second).unwrap()[..], &image[..]);
}

#[tokio::test]
async fn a_drop_can_go_into_a_folder_of_the_drops_folder() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let transfers = transfers(&sandbox);
    let upload = Upload {
        source: UploadSource::Bytes {
            name: "main.rs".to_owned(),
            data: Arc::from(&b"fn main() {}"[..]),
        },
        destination: RemoteDestination::DropFolder {
            session_id: session.clone(),
            folder: PathBuf::from("project/src"),
            new: false,
        },
        if_exists: IfExists::Refuse,
    };
    let path = finished_path(&settled(&mut transfers.upload(upload)).await);
    assert!(
        path.ends_with(format!("drops/{session}/project/src/main.rs")),
        "{path:?}"
    );
    assert_eq!(fs::read(&path).unwrap(), b"fn main() {}");
}

#[tokio::test]
async fn nothing_is_overwritten_without_a_decision() {
    let sandbox = Sandbox::new();
    let local = local_dir(&sandbox);
    let source = local.as_path().join("notes.txt");
    fs::write(&source, "new notes").unwrap();
    fs::write(sandbox.home.join("notes.txt"), "old notes").unwrap();
    let transfers = transfers(&sandbox);

    // Upload over an existing file: refused, until the user decides.
    let mut up = transfers.upload(upload_file(&source, Path::new("")));
    let status = settled(&mut up).await;
    assert_eq!(failed_kind(&status), TransferErrorKind::Exists);
    assert_eq!(
        fs::read_to_string(sandbox.home.join("notes.txt")).unwrap(),
        "old notes"
    );
    assert!(transfers.retry(up.id(), Some(IfExists::Replace)));
    finished_path(&settled(&mut up).await);
    assert_eq!(
        fs::read_to_string(sandbox.home.join("notes.txt")).unwrap(),
        "new notes"
    );

    // Download over an existing file: the same.
    let mut down = transfers.download(download(Path::new("notes.txt"), local.as_path()));
    let status = settled(&mut down).await;
    assert_eq!(failed_kind(&status), TransferErrorKind::Exists);
    assert!(partials(local.as_path()).is_empty(), "nothing was copied");
    assert!(transfers.retry(down.id(), Some(IfExists::KeepBoth)));
    let kept = finished_path(&settled(&mut down).await);
    assert_eq!(kept, local.as_path().join("notes-1.txt"));
    assert_eq!(fs::read_to_string(&source).unwrap(), "new notes");
}

#[tokio::test]
async fn transfers_run_in_order_and_fail_on_their_own() {
    let sandbox = Sandbox::new();
    let local = local_dir(&sandbox);
    let names = ["a.txt", "b.txt", "c.txt"];
    for name in names {
        fs::write(local.as_path().join(name), name).unwrap();
    }
    let transfers = transfers(&sandbox);

    let mut a = transfers.upload(upload_file(&local.as_path().join("a.txt"), Path::new("")));
    let mut b = transfers.upload(upload_file(
        &local.as_path().join("b.txt"),
        Path::new("missing/"),
    ));
    let mut c = transfers.upload(upload_file(&local.as_path().join("c.txt"), Path::new("")));

    finished_path(&settled(&mut a).await);
    assert_eq!(
        failed_kind(&settled(&mut b).await),
        TransferErrorKind::NotFound
    );
    finished_path(&settled(&mut c).await);
    let ids: Vec<_> = transfers.list().iter().map(|s| s.id).collect();
    assert_eq!(ids, [a.id(), b.id(), c.id()]);
    transfers.forget(b.id());
    assert_eq!(transfers.list().len(), 2);
}

#[tokio::test]
async fn a_cancelled_transfer_leaves_nothing_behind() {
    let sandbox = Sandbox::new();
    let local = local_dir(&sandbox);
    let data = content(64 * 1024 * 1024);
    let source = local.as_path().join("big.bin");
    fs::write(&source, &data).unwrap();
    fs::write(sandbox.home.join("big.bin"), &data).unwrap();
    // A small window keeps the copy slow enough to catch it midway.
    let transfers = transfers_with(
        &sandbox,
        TransferOptions {
            window: 256 * 1024,
            ..TransferOptions::default()
        },
    );
    fs::create_dir(sandbox.home.join("up")).unwrap();

    let mut up = transfers.upload(upload_file(&source, Path::new("up")));
    let mut queued = transfers.upload(upload_file(&source, Path::new("up/second.bin")));
    wait_for_progress(&mut up, 1024 * 1024).await;
    up.cancel();
    queued.cancel();
    assert_eq!(settled(&mut up).await.state, TransferState::Cancelled);
    assert_eq!(settled(&mut queued).await.state, TransferState::Cancelled);
    let left: Vec<_> = fs::read_dir(sandbox.home.join("up")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");

    let mut down = transfers.download(download(
        Path::new("big.bin"),
        &local.as_path().join("copy.bin"),
    ));
    wait_for_progress(&mut down, 1024 * 1024).await;
    down.cancel();
    assert_eq!(settled(&mut down).await.state, TransferState::Cancelled);
    assert!(!local.as_path().join("copy.bin").exists());
    assert!(partials(local.as_path()).is_empty());
}

/// Names of the files created in the directory `inotify` watches since
/// the last call.
fn created(inotify: &rustix::fd::OwnedFd) -> Vec<String> {
    use rustix::fs::inotify::{ReadFlags, Reader};
    let mut buf = [std::mem::MaybeUninit::uninit(); 4096];
    let mut reader = Reader::new(inotify, &mut buf);
    let mut names = Vec::new();
    loop {
        match reader.next() {
            Ok(event) if event.events().contains(ReadFlags::CREATE) => names.push(
                event
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
            Ok(_) => {}
            Err(rustix::io::Errno::WOULDBLOCK) => return names,
            Err(error) => panic!("reading inotify: {error}"),
        }
    }
}

#[tokio::test]
async fn a_cancelled_upload_is_gone_from_the_host_when_it_says_cancelled() {
    use rustix::fs::inotify;
    let sandbox = Sandbox::new();
    let local = local_dir(&sandbox);
    let source = local.join("big.bin");
    fs::write(&source, content(16 * 1024 * 1024)).unwrap();
    let transfers = transfers_with(
        &sandbox,
        TransferOptions {
            window: 256 * 1024,
            ..TransferOptions::default()
        },
    );
    let up_dir = sandbox.home.join("up");
    fs::create_dir(&up_dir).unwrap();
    fs::create_dir(sandbox.home.join("later")).unwrap();

    let mut up = transfers.upload(upload_file(&source, Path::new("up")));
    wait_for_progress(&mut up, 1024 * 1024).await;
    // Every file created in the destination folder from now on.
    let watch = inotify::init(inotify::CreateFlags::NONBLOCK).unwrap();
    inotify::add_watch(&watch, &up_dir, inotify::WatchFlags::CREATE).unwrap();
    up.cancel();
    assert_eq!(settled(&mut up).await.state, TransferState::Cancelled);
    assert!(partials(&up_dir).is_empty(), "{:?}", partials(&up_dir));

    // The queue runs one Transfer at a time, in order: once a later one
    // has finished, nothing more of the cancelled one happens.
    let mut later = transfers.upload(Upload {
        source: UploadSource::Bytes {
            name: "later.txt".to_owned(),
            data: Arc::from(&b"later"[..]),
        },
        destination: RemoteDestination::Path("later".into()),
        if_exists: IfExists::Refuse,
    });
    finished_path(&settled(&mut later).await);
    assert_eq!(created(&watch), Vec::<String>::new());
    assert!(partials(&up_dir).is_empty(), "{:?}", partials(&up_dir));
}

#[tokio::test]
async fn interrupted_transfers_resume_where_they_stopped() {
    let sandbox = Sandbox::new();
    let local = local_dir(&sandbox);
    let data = content(64 * 1024 * 1024);
    let source = local.as_path().join("big.bin");
    fs::write(&source, &data).unwrap();
    fs::write(sandbox.home.join("remote.bin"), &data).unwrap();
    let transfers = transfers_with(
        &sandbox,
        TransferOptions {
            window: 256 * 1024,
            ..TransferOptions::default()
        },
    );

    // The transfer process dies midway: the upload is Interrupted, and a
    // retry goes on from what arrived.
    let mut up = transfers.upload(upload_file(&source, Path::new("")));
    wait_for_progress(&mut up, 8 * 1024 * 1024).await;
    for pid in transfer_pids(&sandbox) {
        kill(pid, "KILL");
    }
    let status = settled(&mut up).await;
    assert!(
        matches!(status.state, TransferState::Interrupted { .. }),
        "{status:?}"
    );
    assert!(transfers.retry(up.id(), None));
    let status = settled(&mut up).await;
    let remote = finished_path(&status);
    assert!(status.resumed_from >= 8 * 1024 * 1024, "{status:?}");
    assert_eq!(fs::read(&remote).unwrap(), data);

    // A download, resumed on a "new connection".
    let mut down = transfers.download(download(Path::new("remote.bin"), local.as_path()));
    wait_for_progress(&mut down, 8 * 1024 * 1024).await;
    for pid in transfer_pids(&sandbox) {
        kill(pid, "KILL");
    }
    let status = settled(&mut down).await;
    assert!(
        matches!(status.state, TransferState::Interrupted { .. }),
        "{status:?}"
    );
    transfers.reconnect(launcher(&sandbox));
    let status = settled(&mut down).await;
    let path = finished_path(&status);
    assert!(status.resumed_from >= 8 * 1024 * 1024, "{status:?}");
    assert_eq!(fs::read(&path).unwrap(), data);
    assert!(partials(local.as_path()).is_empty());

    // The channel closes once the queue is empty.
    let closed = tokio::time::timeout(TIMEOUT, async {
        while !transfer_pids(&sandbox).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(closed.is_ok(), "the transfer channel stays open while idle");
}

#[tokio::test]
async fn a_changed_source_is_copied_again_from_the_start() {
    let sandbox = Sandbox::new();
    let local = local_dir(&sandbox);
    let data = content(32 * 1024 * 1024);
    fs::write(sandbox.home.join("remote.bin"), &data).unwrap();
    let transfers = transfers_with(
        &sandbox,
        TransferOptions {
            window: 256 * 1024,
            ..TransferOptions::default()
        },
    );

    let mut down = transfers.download(download(Path::new("remote.bin"), local.as_path()));
    wait_for_progress(&mut down, 4 * 1024 * 1024).await;
    for pid in transfer_pids(&sandbox) {
        kill(pid, "KILL");
    }
    settled(&mut down).await;
    // The file on the Host changes before the retry.
    let changed = content(1024 * 1024 + 5);
    fs::write(sandbox.home.join("remote.bin"), &changed).unwrap();
    assert!(transfers.retry(down.id(), None));
    let status = settled(&mut down).await;
    let path = finished_path(&status);
    assert_eq!(status.resumed_from, 0, "{status:?}");
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[tokio::test]
async fn cancelling_an_interrupted_upload_deletes_what_reached_the_host() {
    let sandbox = Sandbox::new();
    let local = local_dir(&sandbox);
    let data = content(32 * 1024 * 1024);
    let source = local.join("big.bin");
    fs::write(&source, &data).unwrap();
    let transfers = transfers_with(
        &sandbox,
        TransferOptions {
            window: 256 * 1024,
            ..TransferOptions::default()
        },
    );

    let mut up = transfers.upload(upload_file(&source, Path::new("")));
    wait_for_progress(&mut up, 4 * 1024 * 1024).await;
    for pid in transfer_pids(&sandbox) {
        kill(pid, "KILL");
    }
    settled(&mut up).await;
    assert_eq!(
        partials(&sandbox.home).len(),
        1,
        "the partial file stays for a resume"
    );

    up.cancel();
    assert_eq!(up.status().state, TransferState::Cancelled);
    let cleaned = tokio::time::timeout(TIMEOUT, async {
        while !partials(&sandbox.home).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(cleaned.is_ok(), "left: {:?}", partials(&sandbox.home));
    assert!(!sandbox.home.join("big.bin").exists());
}
