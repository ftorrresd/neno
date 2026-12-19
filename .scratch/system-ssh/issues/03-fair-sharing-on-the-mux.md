# 03: Fair sharing on the mux

**What to build:** The mux shares its one stream fairly: per-channel credit and round-robin sending, so a Transfer or a busy Session never delays a keystroke on another channel beyond today's window bound. Uploads, downloads and Drops run through the mux.

**Blocked by:** 02 (Tracer: a Host through one ssh run)

**Status:** ready-for-agent

- [ ] Flow control is credit-based per channel; a channel out of credit never blocks the others.
- [ ] A test floods one channel and measures a round trip on another within the bound.
- [ ] Uploads, downloads and Drops work through the mux in a container test.
- [ ] The mux's frames are a fuzz target with seeds, and the protocol fuzz target decodes the new messages.
