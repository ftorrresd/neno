# 04: Value steps and Rename

**Spec:** `.scratch/command-palette/spec.md`

**What to build:** Commands that need a value continue as a second step in the same box instead of opening a dialog. Rename session is the first such command. Upload…, Download… and Theme… reuse the step later.

**Blocked by:** 02 (The command palette)

**Status:** resolved

- [x] A value step replaces the result list in the same box, either as a text field or as a list.
- [x] Enter confirms the value, and Esc goes back one step to the result list.
- [x] 'Rename session' fills in the current name, and the new name is stored on the Host, so other Clients see it.
- [x] The value-step mechanism is reusable by later commands, and its list form can run a callback on every move, which the Theme picker's preview needs.

## Comments

- The list form is built and unit-tested (`app/connection/value_step.rs`: fuzzy filter, `Moved` on every highlight move, Enter/Esc), but no command uses it yet: Theme… (themes 06) and Open recipe… (recipes 05) wire it through `serves_step`/`step_form`/`step_moved`/`step_left`/`step_confirmed` in `palette.rs`.
- Run by its key (not from the results), a value step opens the box at the step, and Esc closes it, since there are no results to go back to.
- A double-click on a Tab still opens M25's rename dialog; only the `session.rename` command asks in the palette's box.
- A value that can't be used (a name over 256 bytes, the Session not attached) keeps the step open with the reason on its prompt line (`ListPicker::set_prompt`, new).
- Resolved: merged into integration/all-specs in 6d0edfa (branch ticket/P04); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
