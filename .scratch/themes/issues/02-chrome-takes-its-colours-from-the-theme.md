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
