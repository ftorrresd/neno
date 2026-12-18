# 32: Transfer channel

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Files can move between the Client's computer and a Host through `neno-server` on a channel of their own, verified, resumable and never overwriting anything silently (ADR 0004). This ticket delivers the headless mechanism that Drops and Transfers both use.

**Blocked by:** 15 (Attach to a Session through the bridge (headless))

**Status:** resolved

- [x] `neno-server transfer` runs on its own SSH channel, and the client core keeps a Transfer queue.
- [x] Every file is checked by SHA-256 on arrival. Interrupted copies resume. Files are renamed into place atomically with private modes, and quotas are enforced.
- [x] An existing file is never overwritten without an explicit overwrite decision.
- [x] The headless API covers upload and download with progress and cancel.
- [x] Typing latency during a large Transfer stays within the input budget (measured).

## Comments

- Latency was measured on a busy shared WSL2 machine (load 17–30 on 22 cores), in a debug build, over rootless podman's localhost link, not on a reference machine (ticket 40). It is the keystroke-to-echo round trip with a 512 MiB upload, then download, on the same SSH connection. The test asserts the Transfer adds at most the 10 ms budget to the p95. With the default 512 KiB window the p95 went from 3.4 ms idle to 7.3 ms during the upload and 5.0 ms during the download (another run: 7.3, 12.5 and 8.0 ms). A 1 MiB window added up to 8 ms during downloads, so the default is 512 KiB. The cost is throughput over long round trips (at most one window per round trip, about 10 MB/s at 50 ms); `TransferOptions::window` changes it.
- The total storage quota applies to Drops, the only Transfers that land in neno's own directories. Other uploads are checked against the free space on the destination's file system. The total quota is the bridge's default unless the Client passes another.
- Drops are stored in `drops/<session>/` under the machine's cache directory. Deleting them when their Session Ends, and after seven days when a Client connects, is ticket 33.
- Uploads and downloads run one at a time per Host, in queue order, on one transfer channel that closes when the queue is empty. A Drop queued behind a big Transfer waits for it.
- An interrupted Transfer resumes when asked (`Transfers::retry`, or `Transfers::reconnect` with a new connection). Calling `reconnect` automatically after a dropped link is ticket 16; showing and retrying in the GUI is ticket 35.
- On a file system without `renameat2(RENAME_NOREPLACE)` and without hard links, the no-overwrite rename falls back to a check followed by a rename, which leaves a short race. That path is untested; every test file system here supports the first.
- Resolved: merged into integration/all-specs in 853b2f8 (branch ticket/M32); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
