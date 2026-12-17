# 32: Transfer channel

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Files can move between the Client's computer and a Host through `neno-server` on a channel of their own, verified, resumable and never overwriting anything silently (ADR 0004). This ticket delivers the headless mechanism that Drops and Transfers both use.

**Blocked by:** 15 (Attach to a Session through the bridge (headless))

**Status:** ready-for-agent

- [ ] `neno-server transfer` runs on its own SSH channel, and the client core keeps a Transfer queue.
- [ ] Every file is checked by SHA-256 on arrival. Interrupted copies resume. Files are renamed into place atomically with private modes, and quotas are enforced.
- [ ] An existing file is never overwritten without an explicit overwrite decision.
- [ ] The headless API covers upload and download with progress and cancel.
- [ ] Typing latency during a large Transfer stays within the input budget (measured).
