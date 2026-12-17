# 24: Selection and the text clipboard

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Copying and pasting work as in other terminals, and a yank inside a remote vim lands on the local clipboard.

**Blocked by:** 04 (The worker answers terminal queries), 21 (A window shows a live Session)

**Status:** ready-for-agent

- [ ] Mouse selection works, including word and line selection.
- [ ] Ctrl+Shift+C copies and Ctrl+Shift+V pastes. Pasted text is sent as a bracketed paste when the program has enabled it.
- [ ] OSC 52 clipboard writes from a Session reach the local clipboard when this Client holds Control.
- [ ] Clipboard writes can be turned off per Host in the config file.
- [ ] Programs can never read the local clipboard.
