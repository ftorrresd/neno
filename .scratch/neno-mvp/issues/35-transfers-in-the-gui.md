# 35: Transfers in the GUI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Files can be uploaded to where the user is working, and downloaded from inside a Session, with visible progress and a way to cancel.

**Blocked by:** 08 (Bash shell integration), 25 (Title bar and Tabs), 32 (Transfer channel), command-palette 04 (Value steps and Rename)

**Status:** ready-for-agent

- [ ] Shift+drop copies files into the Session's current directory, as reported by shell integration, instead of making a Drop.
- [x] Running `neno get <file>` inside a Session downloads that file to the computer's Downloads folder.
- [x] 'Upload…' and 'Download…' commands in the command palette ask for a remote path in a value step.
- [x] A progress view shows each Transfer and can cancel it.
- [x] neno asks before overwriting an existing file, and an interrupted Transfer resumes after a reconnect.

## Comments

- Shift+drop: the window's side is built and tested (`Connection::files_shift_dropped`: uploads into the cwd the shell integration reported, refuses folders and unknown directories with a banner), but the platform's drop event (`Event::FilesDropped`) is ticket 33's, not yet merged: when M33 lands, its `Event::FilesDropped` arm must call `files_shift_dropped` when `mods` has Shift. Left unticked until then.
- Resume after a reconnect: tested at the GUI seam by killing the Host's transfer process and pressing the toast's Retry, which calls `Connection::resume_transfers` (`Transfers::retry` + `Transfers::reconnect` with a fresh launcher). Ticket 27's reconnecting window must call `resume_transfers()` when its Host is connected again; not wired yet.
- One Transfer queue per window (`TransferQueue` in `transfers.rs`, with `on_activity` waking the window); M33's `DropQueue` is a second one. When M33 merges, make Drops use `self.transfers`' queue and keep one `HostLink::transfer_launcher` (M33's returns `(Launcher, bool)`; this one returns `Launcher`).
- The overwrite question is its own `question` field, not a variant of M31's `WindowDialog` (not merged yet): move it there when M31 lands.
- The progress view is the toasts (one per Transfer, at most three; the rest fold into "N more Transfers" with Cancel all). No golden image of it yet (its progress isn't deterministic); `neno-render`'s toast goldens cover drawing.
- Upload… asks two values in the box: the path on the Host (prefilled with the shell's directory), then the file on this computer (a text path; there is no file chooser, no portal).
- `neno get` reaches the worker through `NENO_SESSION_DIR`, which the shell's `neno` function sets for the one command (the shell's own XDG variables may differ from the worker's). Only a Client that announces `download-requests` is asked; the debug attach command isn't, so `neno get` there says no window shows the Session.

