# 35: Transfers in the GUI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Files can be uploaded to where the user is working, and downloaded from inside a Session, with visible progress and a way to cancel.

**Blocked by:** 08 (Bash shell integration), 25 (Title bar and Tabs), 32 (Transfer channel), command-palette 04 (Value steps and Rename)

**Status:** resolved

- [x] Shift+drop copies files into the Session's current directory, as reported by shell integration, instead of making a Drop.
- [x] Running `neno get <file>` inside a Session downloads that file to the computer's Downloads folder.
- [x] 'Upload…' and 'Download…' commands in the command palette ask for a remote path in a value step.
- [x] A progress view shows each Transfer and can cancel it.
- [x] neno asks before overwriting an existing file, and an interrupted Transfer resumes after a reconnect.

## Comments

- Shift+drop: `Event::FilesDropped` with Shift held (ticket 33's event) goes to `files_shift_dropped`, which uploads into the directory the shell integration reported; folders and an unknown directory get a banner. Tested with synthetic events at Seam 2; the real drag from a file manager with Shift held is not tried here (no desktop; ticket 33's x11_drop test covers the drop itself).
- Resume after a reconnect: when the window's Connection (ticket 27) is Connected again, `resume_transfers` retries every Interrupted Transfer (the shared queue moves to a new link by itself). Tested by killing the local Host's bridge and transfer processes (`an_interrupted_transfer_resumes_by_itself_once_reconnected`) and with the toast's Retry; not tried over a real SSH link drop.
- Transfers share M33's queue (`DropQueue`, now waking the window on every status change, `on_activity`).
- The overwrite question is its own `question` field, not a variant of M31's `WindowDialog` (not merged yet): move it there when M31 lands.
- The progress view is the toasts (one per Transfer, at most three; the rest fold into "N more Transfers" with Cancel all). No golden image of it (its progress isn't deterministic); `neno-render`'s toast goldens cover drawing.
- Upload… asks two values in the box: the path on the Host (prefilled with the shell's directory), then the file on this computer as a typed path (no file chooser or portal).
- `neno get` reaches the worker through `NENO_SESSION_DIR`, which the shell's `neno` function sets for the one command (the shell's own XDG variables may differ from the worker's). Only a Client that announces `download-requests` is asked; the debug attach command doesn't, so `neno get` there says no neno window shows the Session. Not tried in zsh Sessions on container Hosts (the zsh `neno` function changed the same way; local zsh integration tests pass).
- Resolved: merged into integration/all-specs in 32b14c2 (branch ticket/M35); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
