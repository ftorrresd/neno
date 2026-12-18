# 33: Drops by drag and drop

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Dragging a local file onto a Tab copies it to that Host and types its remote path into the Session, so a coding agent running there can read it. The path only goes into the shell it was meant for, and never with Enter.

**Blocked by:** 25 (Title bar and Tabs), 32 (Transfer channel)

**Status:** resolved

- [x] Dropping files onto a Tab copies each one into that Session's private Drops folder in the Host's per-machine cache.
- [x] Each Drop records the Host, Session and generation at drop time. The path is typed only if that Session is still attached, its generation is unchanged and this Client holds Control. Otherwise neno shows the finished path instead.
- [x] The path is quoted only when needed, inserted as a bracketed paste when the program supports it, and followed by a space, never Enter. Control characters can't get in.
- [x] Switching Tabs while a Drop is copying doesn't change where its path goes.
- [x] Several files are copied separately, each succeeding or failing on its own.
- [x] neno asks before Dropping a directory or a very large file.
- [x] Drops are deleted when their Session Ends, and Drops older than seven days are deleted when a Client connects.

## Comments

- M33 (branch `ticket/M33`): Seam 2 tests in `crates/neno/tests/drops.rs`; Host side in `crates/neno-server/tests/transfer.rs`; X11 drops through XDND on a private Xvfb in `cargo test -p neno-platform --test x11_drop` (NENO_DISPLAY_TESTS=1). Notes: `transfers.md`, `clipboard-dnd.md`.
- Unverified: drops on Wayland (no drag source on WSLg or headless Weston) and from real file managers (GNOME Files, Dolphin).
- The "generation changed (Recovered while copying)" case is in the code (`type_drop`) but has no test: the race is hard to stage; the not-attached and no-Control cases are tested.
- Deviation: a folder is Dropped whole into `drops/<session>/<folder>/` (new `PutFile.drop_folder` field and `drop-folders` capability; older `neno-server`s refuse folder Drops with a message). Dropping the same folder again lands beside it under the next free name (`project-1`, as files kept beside each other are named; `PutFile.drop_folder_new`), and that path is typed; nothing is replaced. Files are asked about above 100 MiB.
- Shift+drop is reported (`Event::FilesDropped.mods`) but still Drops; the Transfer into the Session's directory is ticket 35's.
- Resolved: merged into integration/all-specs in 0ce5079 (branch ticket/M33); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
- Validation (564e0fc, 5fe7b6f): `drops::a_tab_closed_while_its_drop_copies_gets_the_path_in_a_banner_not_typed`, `a_session_recovered_before_its_drop_arrives_gets_the_path_in_a_banner_not_typed`.
