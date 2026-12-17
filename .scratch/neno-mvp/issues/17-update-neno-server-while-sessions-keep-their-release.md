# 17: Update neno-server while Sessions keep their Release

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** A newer Client works with the older `neno-server` already on a Host, and offers to Update it. Updating installs the new Release beside the old one: running Sessions stay on their Release, and new ones use the new Release (ADR 0009).

**Blocked by:** 15 (Attach to a Session through the bridge (headless))

**Status:** ready-for-agent

- [ ] Each Client release declares the oldest `neno-server` Release it supports. Features are enabled from the capabilities the server announces.
- [ ] When a Host's newest Release is older than the Client's own, the client core reports an Update decision: asked once per Host per Client release, with a stored 'don't ask again for this Host'. An Update can also be requested at any time.
- [ ] Updating installs the new Release beside the old. Running Sessions stay on their own Release and new Sessions use the new one. Declining keeps everything, new Sessions included, on the old Release.
- [ ] Each Session is served by the bridge of its own Release, so one Host can have several bridges running.
- [ ] A Host below the Client's floor must be Updated. Its older Sessions are listed but can't be attached.
- [ ] An older Client uses its own Release for its new Sessions and labels newer Sessions as needing a newer neno.
- [ ] A Release that no Session uses any more is deleted.
- [ ] Tests use two Releases built from the current tree with different identities. The tag-based matrix is ticket 38.
