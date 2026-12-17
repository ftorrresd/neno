# 04: Value steps and Rename

**Spec:** `.scratch/command-palette/spec.md`

**What to build:** Commands that need a value continue as a second step in the same box instead of opening a dialog. Rename session is the first such command. Upload…, Download… and Theme… reuse the step later.

**Blocked by:** 02 (The command palette)

**Status:** ready-for-agent

- [ ] A value step replaces the result list in the same box, either as a text field or as a list.
- [ ] Enter confirms the value, and Esc goes back one step to the result list.
- [ ] 'Rename session' fills in the current name, and the new name is stored on the Host, so other Clients see it.
- [ ] The value-step mechanism is reusable by later commands, and its list form can run a callback on every move, which the Theme picker's preview needs.
