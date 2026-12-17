# 05: Opening Recipes from the GUI (Tabs only)

**Spec:** `.scratch/recipes/spec.md`

**What to build:** Recipes can be opened from the command palette, from a key, or with `neno --recipe <name>`. neno opens or focuses each Host's window and its Tabs. This ticket never sends commands, so no version of neno can run a Recipe's commands without approval. Running them comes with approval in ticket 06.

**Blocked by:** 04 (Opening a Recipe (headless client core)), neno-mvp 26 (One window per Host, and the host picker), command-palette 02 (The command palette), command-palette 04 (Value steps and Rename)

**Status:** ready-for-agent

- [ ] Every Recipe becomes a command `recipe.open.<name>` (ADR 0016), regenerated on reload, found by typing its name in the palette and bindable in `[keys]`.
- [ ] 'Open recipe…' lists every Recipe in a value step.
- [ ] `neno --recipe <name>` reaches the running instance, or starts neno. An unknown name is an error that lists the Recipes.
- [ ] Opening a Recipe opens or focuses each Host's window (ADR 0003), adds new Tabs in Recipe order after the existing ones, and focuses the marked or first Tab.
- [ ] An unreachable Host shows its connection state, and its Tabs open once it connects. Closing that window cancels its part.
- [ ] No Recipe opens on its own at launch.
- [ ] Tested at the GUI seam with golden images for the palette entries.
