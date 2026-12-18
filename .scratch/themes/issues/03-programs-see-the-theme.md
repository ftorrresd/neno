# 03: Programs see the Theme

**Spec:** `.scratch/themes/spec.md`

**What to build:** Programs in a Session get the Theme's colours and its light/dark answer, never the desktop's. Programs that asked are told when it changes. Colours a program set itself survive a switch, and Recovery clears them (ADR 0006).

**Blocked by:** 01 (Bundled Themes colour the terminal), neno-mvp 04 (The worker answers terminal queries), neno-mvp 05 (Control: the latest attach takes it, others are read-only), neno-mvp 09 (Reboot recovery), neno-mvp 15 (Attach to a Session through the bridge (headless))

**Status:** resolved

- [x] Presentation facts carry the Theme's colours and its light/dark value: the explicit value if the Theme states one, otherwise light when the background's relative luminance is above 0.5.
- [x] They are sent on attach, when a kept Theme changes, and when Control moves.
- [x] Light/dark queries (`CSI ? 996 n`) are answered through libghostty-vt's colour-scheme callback.
- [x] When a program has enabled mode 2031, the worker sends the colour-scheme report on every colour change, even when the light/dark value is the same.
- [x] Colours a program set itself (OSC 4, 10, 11, 12 and 21) survive a Theme switch. Recovery clears them before the new shell starts.
- [x] With two Clients using different Themes, each draws the Session in its own Theme, replies follow the Client in Control, and moving Control produces a report.
- [x] Tested at the client-core seam with a test program in the Session recording replies and reports.

## Comments

- Built by T03 as tests only: the worker, protocol and client-core code (M04, M05, M09, T01) already did what the criteria ask; the tests are `crates/neno-server/tests/themes.rs` (client core over local bridges in a sandbox, every scenario incl. simulated reboot + Recovery) and a Theme step in the container test `crates/neno-client-core/tests/sessions.rs` (all six distros, run locally). The test program is `crates/neno-server/tests/programs/theme-probe.sh`.
- "Previewing produces neither a report nor new replies" is not tested here: a preview never reaches the client core (it only changes the window). Themes 06 owns that check.
- The light/dark rule (G02) uses Ghostty's brightness (Rec. 709 weights on the stored sRGB channels), not WCAG relative luminance as the spec words it; the spec says "the same rule Ghostty uses", so it was kept.
- Recovery's existing reset (OSC 104/110/111/112) also clears colours set with Kitty's OSC 21 (same colour slots); verified for palette colours and the default background.
- Resolved: merged into integration/all-specs in fff4ec7 (branch ticket/T03); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
