# 02: Chrome takes its colours from the Theme

**Spec:** `.scratch/themes/spec.md`

**What to build:** neno's own window (tab strip, title bar, dialogs, command palette and Control bar) takes its colours from the Theme, so the whole window looks like one piece. Its text stays readable in every Theme.

**Blocked by:** 01 (Bundled Themes colour the terminal), neno-mvp 25 (Title bar and Tabs)

**Status:** ready-for-agent

- [ ] The active Tab uses the terminal background. The tab strip and title bar use the background shifted slightly toward the foreground, and chrome text uses the foreground.
- [ ] Alert markers use the Theme's yellow, and the read-only Control bar uses its blue.
- [ ] List selection in dialogs and the command palette uses the selection colours.
- [ ] Worked-out text colours are adjusted until they reach at least 4.5:1 contrast (WCAG) against their background.
- [ ] CI checks that every bundled Theme's chrome passes the contrast rule.
- [ ] Golden images cover a dark Theme, a light Theme and a deliberately low-contrast Theme.

## Comments

- G02 (branch `ticket/G02`) built the chrome colours in `crates/neno-theme` (`Theme::chrome()`, `Chrome`, `ChromeRole`, `MINIMUM_CONTRAST`): active Tab = background; tab strip, title bar and dialogs = background moved 10% toward the foreground; Alert markers = colour 3; Control bar = colour 4 with background or foreground text, whichever reads better; list selection = selection colours; worked-out text is moved in lightness to at least 4.5:1, and a test checks every bundled Theme's chrome passes. Still for this ticket: drawing it, the own title bar and golden images. API: the shared notes `themes-core.md` and `cargo doc -p neno-theme`.
