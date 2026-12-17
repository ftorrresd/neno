# 05: Control: the latest attach takes it, others are read-only

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Exactly one attacher holds Control of a Session: the right to type and set its size. Whoever attaches most recently takes it, and everyone else becomes read-only. Input is fenced so that nothing is applied twice or from a stale generation.

**Blocked by:** 03 (Re-attach shows the current screen)

**Status:** ready-for-agent

- [ ] A new attach takes Control. The previous holder is told and becomes read-only.
- [ ] Only the holder's input and resize are accepted, and the Session's size follows the holder.
- [ ] Each input carries a client ID, a token proving that client holds Control, the generation and a monotonic input ID. The live worker drops duplicates and rejects input from another generation.
- [ ] Input whose delivery is uncertain is never replayed.
- [ ] A take-back request from a read-only attacher moves Control to it.
- [ ] Test with two debug attach commands: Control handover, read-only input rejected, resize following the holder.
