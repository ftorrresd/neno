# 05: Control: the latest attach takes it, others are read-only

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Exactly one attacher holds Control of a Session: the right to type and set its size. Whoever attaches most recently takes it, and everyone else becomes read-only. Input is fenced so that nothing is applied twice or from a stale generation.

**Blocked by:** 03 (Re-attach shows the current screen)

**Status:** resolved

- [x] A new attach takes Control. The previous holder is told and becomes read-only.
- [x] Only the holder's input and resize are accepted, and the Session's size follows the holder.
- [x] Each input carries a client ID, a token proving that client holds Control, the generation and a monotonic input ID. The live worker drops duplicates and rejects input from another generation.
- [x] Input whose delivery is uncertain is never replayed.
- [x] A take-back request from a read-only attacher moves Control to it.
- [x] Test with two debug attach commands: Control handover, read-only input rejected, resize following the holder.

## Comments

- When the holder leaves, Control passes to the attacher that held it most recently before (the spec's "exactly one attached Client holds Control"), not to nobody as in M04; the new holder hears so and sends its size.
- Presentation facts from a read-only attacher are now refused with the new `NotInControl` code instead of M04's `PermissionDenied`; M04's test was updated.
- Duplicate input is dropped without a reply. Each input ID counts as used once it arrives, even if the input is then refused, so it can never be applied later.
- Re-attaching after a dropped link always takes Control, even for a Client that was read-only before; ticket 16 may want an Attach flag to re-attach read-only (fields 50–59 are this ticket's band).
- Input from another generation is tested by sending a wrong generation number: the generation never changes in a running worker until Recovery (ticket 09) exists.
- Resolved: merged into integration/all-specs in 48453c5 (branch ticket/M05); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
- Fix pass 4396088 (merged in 11c5e9e): Control is checked before an input ID counts as used, so a read-only attacher can't use up the holder's input IDs (`control::a_read_only_attacher_cannot_use_up_the_holders_input_ids`).
- The earlier comment that each input ID counts as used once it arrives, even if the input is then refused, no longer holds since 4396088.
