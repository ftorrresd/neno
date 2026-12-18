# 04: The worker answers terminal queries

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Programs in a Session get answers to their terminal queries from the worker, with no network round trip, even while nothing is attached (ADR 0006). Whoever attaches sends presentation facts the worker can't see for itself. OSC 52 clipboard writes are passed on, and clipboard reads are refused.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live)

**Status:** resolved

- [x] A presentation-facts message, sent on attach and whenever the values change, carries the background, foreground and cursor colours, all 256 terminal colours, the cell size in pixels, and the light/dark value.
- [x] The worker sets those colours as its libghostty-vt defaults, and always has a background and foreground set so colour queries get replies. The last facts received are stored in the Session's metadata and used while detached.
- [x] Device attributes, cursor position, cell size and colour queries are answered through the worker's PTY. The attach side never answers.
- [x] A program started in a detached Session gets its replies and doesn't hang.
- [x] OSC 52 clipboard writes become clipboard-write events for the attacher in Control. Clipboard reads are refused.
- [x] Test: a small program inside the Session sends each query and records the replies, both attached and detached.

## Comments

- Nothing sends presentation facts yet except the tests' protocol-level Client: the Client (client core, themes 03) must send `PresentationFacts` (body 13) on attach, when a kept Theme changes and when Control moves to it. The debug attach command sends none, so the worker keeps the last facts it got.
- Control is minimal until 05: the latest attach takes it, and when that attacher leaves nobody holds it. Only presentation facts (others get PermissionDenied) and clipboard writes (body 14) follow it; input and resize are still taken from every attacher.
- Before any Client sent facts, the worker answers with the default Theme (Tokyo Night, dark) and a guessed 8×16-pixel cell.
- Beyond the ticket, in the same code: programs that set mode 2031 get a colour-scheme report on every colour change, and mode 2048 an in-band size report when the cell size changes (the worker half of themes 03). The debug attach command takes queries out of what it shows, so the terminal running it can't answer a second time through stdin.
- Clipboard writes over about 1 MiB (the frame limit) are dropped with a log line. Kitty's OSC 5522 writes are acknowledged as done even when nobody is in Control.
- Left at libghostty-vt's defaults: XTVERSION reports `libghostty`, DA1 doesn't advertise clipboard support, XTGETTCAP `TN` gets no answer.
- The facts are stored in `session.json` but not read back; Recovery (09) should start the new worker with them.
- Fixed a race in M02's `tests/worker.rs` that failed once under load (the Session ID was read before its pipe was drained).
- Resolved: merged into integration/all-specs in 863723e (branch ticket/M04); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
