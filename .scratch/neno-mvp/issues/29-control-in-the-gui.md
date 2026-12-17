# 29: Control in the GUI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** When another computer takes Control of a Session, the Tab here becomes read-only and says why, and Control can be taken back with one click or from the command palette.

**Blocked by:** 05 (Control: the latest attach takes it, others are read-only), 16 (Reconnect after a dropped network), 25 (Title bar and Tabs), command-palette 02 (The command palette)

**Status:** ready-for-agent

- [ ] A read-only Tab shows a 'Controlled from <computer> — Take back' bar.
- [ ] Take back moves Control to this Client, and the bar disappears.
- [ ] 'Take back Control' appears in the command palette only in a read-only Tab.
- [ ] While the Host is disconnected, typing is disabled and the Tab shows why.
- [ ] Golden images cover the read-only bar.
