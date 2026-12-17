# 04: The worker answers terminal queries

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Programs in a Session get answers to their terminal queries from the worker, with no network round trip, even while nothing is attached (ADR 0006). Whoever attaches sends presentation facts the worker can't see for itself. OSC 52 clipboard writes are passed on, and clipboard reads are refused.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live)

**Status:** ready-for-agent

- [ ] A presentation-facts message, sent on attach and whenever the values change, carries the background, foreground and cursor colours, all 256 terminal colours, the cell size in pixels, and the light/dark value.
- [ ] The worker sets those colours as its libghostty-vt defaults, and always has a background and foreground set so colour queries get replies. The last facts received are stored in the Session's metadata and used while detached.
- [ ] Device attributes, cursor position, cell size and colour queries are answered through the worker's PTY. The attach side never answers.
- [ ] A program started in a detached Session gets its replies and doesn't hang.
- [ ] OSC 52 clipboard writes become clipboard-write events for the attacher in Control. Clipboard reads are refused.
- [ ] Test: a small program inside the Session sends each query and records the replies, both attached and detached.
