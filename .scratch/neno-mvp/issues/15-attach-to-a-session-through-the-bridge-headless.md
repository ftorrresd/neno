# 15: Attach to a Session through the bridge (headless)

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The client core library can list, create, attach and detach Sessions on a Host over SSH, end to end, with no GUI. Each attached Session has a replica terminal in the Client that stays identical to the worker's. This is the main test seam for everything above it.

**Blocked by:** 03 (Re-attach shows the current screen), 05 (Control: the latest attach takes it, others are read-only), 14 (Install neno-server on a Host)

**Status:** ready-for-agent

- [ ] `neno-server bridge --stdio` runs over a non-PTY exec channel. Hello exchanges Release identity and capabilities, and stdout carries only frames.
- [ ] The bridge finds workers through their sockets and Session records and connects to them directly. There is no daemon (ADR 0001).
- [ ] The client core API covers listing, creating, attaching and detaching Sessions, terminal input and output, resize and presentation facts.
- [ ] Each attached Session has a libghostty-vt replica in the Client fed the same bytes as the worker. Their semantic digests match after attach and during live output.
- [ ] One SSH transport per Host carries separate channels for control and terminal streams.
- [ ] Attaching an Interrupted Session through the bridge Recovers it.
- [ ] The bridge checks the total storage quota (2 GiB by default) when a Client connects.
