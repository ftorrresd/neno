# 35: Transfers in the GUI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Files can be uploaded to where the user is working, and downloaded from inside a Session, with visible progress and a way to cancel.

**Blocked by:** 08 (Bash shell integration), 25 (Title bar and Tabs), 32 (Transfer channel), command-palette 04 (Value steps and Rename)

**Status:** ready-for-agent

- [ ] Shift+drop copies files into the Session's current directory, as reported by shell integration, instead of making a Drop.
- [ ] Running `neno get <file>` inside a Session downloads that file to the computer's Downloads folder.
- [ ] 'Upload…' and 'Download…' commands in the command palette ask for a remote path in a value step.
- [ ] A progress view shows each Transfer and can cancel it.
- [ ] neno asks before overwriting an existing file, and an interrupted Transfer resumes after a reconnect.
