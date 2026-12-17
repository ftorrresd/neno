# 06: Session list, names, Terminate and Ended

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Sessions can be listed, named and terminated from the server CLI. A Session whose shell exits, or that is terminated, becomes Ended: everyone attached is told, and its saved state is deleted. Detached Sessions are never cleaned up automatically.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live)

**Status:** ready-for-agent

- [ ] `neno-server session list` shows each Session's name, state, Release, last known working directory and number of attachers.
- [ ] A Session can be given a name. The name is stored in its metadata file, written atomically by that Session's worker only, and every attacher sees the same name.
- [ ] `neno-server session terminate` ends the Session's shell and the programs in it.
- [ ] When the shell exits or is terminated, the Session is Ended: attachers get a Session-ended event and its state directory is deleted.
- [ ] A detached Session is never deleted automatically, however long it has been detached.
- [ ] Killing one worker leaves every other Session running.
