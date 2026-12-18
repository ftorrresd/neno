# 29: Control in the GUI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** When another computer takes Control of a Session, the Tab here becomes read-only and says why, and Control can be taken back with one click or from the command palette.

**Blocked by:** 05 (Control: the latest attach takes it, others are read-only), 16 (Reconnect after a dropped network), 25 (Title bar and Tabs), command-palette 02 (The command palette)

**Status:** resolved

- [x] A read-only Tab shows a 'Controlled from <computer> — Take back' bar.
- [x] Take back moves Control to this Client, and the bar disappears.
- [x] 'Take back Control' appears in the command palette only in a read-only Tab.
- [x] While the Host is disconnected, typing is disabled and the Tab shows why.
- [x] Golden images cover the read-only bar.

## Comments

- The Control bar reads "Controlled from <computer>" with a "Take back" button at its right end (the widget kit's banner layout), not one line of text with a dash.
- "While the Host is disconnected" is shown by M27's Connection banner and title-bar status (no second bar from this ticket); tests check typing stays off and no Control bar shows while reconnecting, and that a resumed attach after another computer took Control comes back read-only under the Control bar.
- Typing in a read-only Tab is dropped without a message (the bar already says why).
- Golden image `control_bar` covers the Control bar in Tokyo Night only (the disconnected banner's look is M27's); not checked on a real display.
- Resolved: merged into integration/all-specs in 08d9bfc (branch ticket/M29); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
