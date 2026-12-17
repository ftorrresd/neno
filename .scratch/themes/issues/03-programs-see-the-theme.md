# 03: Programs see the Theme

**Spec:** `.scratch/themes/spec.md`

**What to build:** Programs in a Session get the Theme's colours and its light/dark answer, never the desktop's. Programs that asked are told when it changes. Colours a program set itself survive a switch, and Recovery clears them (ADR 0006).

**Blocked by:** 01 (Bundled Themes colour the terminal), neno-mvp 04 (The worker answers terminal queries), neno-mvp 05 (Control: the latest attach takes it, others are read-only), neno-mvp 09 (Reboot recovery), neno-mvp 15 (Attach to a Session through the bridge (headless))

**Status:** ready-for-agent

- [ ] Presentation facts carry the Theme's colours and its light/dark value: the explicit value if the Theme states one, otherwise light when the background's relative luminance is above 0.5.
- [ ] They are sent on attach, when a kept Theme changes, and when Control moves.
- [ ] Light/dark queries (`CSI ? 996 n`) are answered through libghostty-vt's colour-scheme callback.
- [ ] When a program has enabled mode 2031, the worker sends the colour-scheme report on every colour change, even when the light/dark value is the same.
- [ ] Colours a program set itself (OSC 4, 10, 11, 12 and 21) survive a Theme switch. Recovery clears them before the new shell starts.
- [ ] With two Clients using different Themes, each draws the Session in its own Theme, replies follow the Client in Control, and moving Control produces a report.
- [ ] Tested at the client-core seam with a test program in the Session recording replies and reports.
