# 06: Session list, names, Terminate and Ended

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Sessions can be listed, named and terminated from the server CLI. A Session whose shell exits, or that is terminated, becomes Ended: everyone attached is told, and its saved state is deleted. Detached Sessions are never cleaned up automatically.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live)

**Status:** resolved

- [x] `neno-server session list` shows each Session's name, state, Release, last known working directory and number of attachers.
- [x] A Session can be given a name. The name is stored in its metadata file, written atomically by that Session's worker only, and every attacher sees the same name.
- [x] `neno-server session terminate` ends the Session's shell and the programs in it.
- [x] When the shell exits or is terminated, the Session is Ended: attachers get a Session-ended event and its state directory is deleted.
- [x] A detached Session is never deleted automatically, however long it has been detached.
- [x] Killing one worker leaves every other Session running.

## Comments

- Verified by `crates/neno-server/tests/session_list.rs` and `tests/terminate.rs` (real binary in a sandbox), and over SSH on all six container Hosts (`tests/hosts_session.rs`, `cargo xtask ci hosts`).
- "Never deleted automatically, however long": tested over seconds, with other Sessions created, Ended and terminated meanwhile; workers have no idle timer, so longer waits rely on that by construction.
- Decision: `session terminate` on an Interrupted Session (record, no live worker) deletes its saved state. Ticket 09 must take its per-Session recovery lock there.
- Decision: a Session's metadata file is `session.json`; `name` and `cwd` were added as optional fields (format stays 1). Until ticket 08, the last known directory is read from `/proc/<shell>/cwd` when the worker is asked, and recorded if it changed.
- Decision: when a Session Ends, its socket and state directory are now deleted before attachers get `SessionEnded`, so whoever hears of the end can no longer find it.
- Decision: `session list` shows two states for now, `running` and `interrupted` (a record whose worker is not running, whatever the boot). Ticket 09 refines this.
- Not handled here (ticket 09): if the system kills the shell before the worker at shutdown, the worker sees a shell exit and deletes the state.
- Protocol: messages 30–34 and fields `Attached.name = 30` and `SessionEnded.terminated = 30`, numbered apart from tickets 03 and 04, which are built at the same time.
- Resolved: merged into integration/all-specs in 154a872 (branch ticket/M06); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
- Fix pass a688e3f (merged in 11c5e9e): a shell that exits with a status above 128 by choice Ends its Session at once; only a death by signal gets the 1 s wait.
- Validation (be133f2): `terminate::a_detached_idle_worker_never_wakes_up` (fc805bd) checks a detached worker has no wake-ups; a single longer timer is left to release checklist item E5 (a Session left detached overnight, 3b4792d).
