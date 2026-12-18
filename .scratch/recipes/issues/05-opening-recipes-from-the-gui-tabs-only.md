# 05: Opening Recipes from the GUI (Tabs only)

**Spec:** `.scratch/recipes/spec.md`

**What to build:** Recipes can be opened from the command palette, from a key, or with `neno --recipe <name>`. neno opens or focuses each Host's window and its Tabs. This ticket never sends commands, so no version of neno can run a Recipe's commands without approval. Running them comes with approval in ticket 06.

**Blocked by:** 04 (Opening a Recipe (headless client core)), neno-mvp 26 (One window per Host, and the host picker), command-palette 02 (The command palette), command-palette 04 (Value steps and Rename)

**Status:** resolved

- [x] Every Recipe becomes a command `recipe.open.<name>` (ADR 0016), regenerated on reload, found by typing its name in the palette and bindable in `[keys]`.
- [x] 'Open recipe…' lists every Recipe in a value step.
- [x] `neno --recipe <name>` reaches the running instance, or starts neno. An unknown name is an error that lists the Recipes.
- [x] Opening a Recipe opens or focuses each Host's window (ADR 0003), adds new Tabs in Recipe order after the existing ones, and focuses the marked or first Tab.
- [x] An unreachable Host shows its connection state, and its Tabs open once it connects. Closing that window cancels its part.
- [x] No Recipe opens on its own at launch.
- [x] Tested at the GUI seam with golden images for the palette entries.

## Comments

- The window's part runs in `connection/recipes.rs` through `HostLink::open_recipe_session` (client-core `Connection`) rather than `RecipeOpening`, so Tabs go through the window's own `open_tab`. With M27 merged, a Host still connecting and a Host whose login failed (after Retry) both open their Tabs once connected (tested); closing the window cancels its part (tested).
- The window of the Tab to focus opens (or is focused) last and gets the activation token; on Wayland `focus()` is only `request_user_attention` (M26).
- `neno --recipe NAME` checks the name against the config file before reaching the running instance; with an invalid config file it starts as `neno` does today (the error is about the config file).
- Sessions are created without commands (`NewSession.commands` empty, Recipe link recorded): R06 adds approval and passes them.
- Resolved: merged into integration/all-specs in e891502 (branch ticket/R05); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
- Fix pass 7f55a47 (merged in 11c5e9e): a `[keys]` entry for a deleted Recipe is a warning and does nothing (`config_keys::a_key_of_an_unknown_recipe_is_a_warning_and_does_nothing`).
- Fix pass f407b82 (merged in 11c5e9e): a notice names the Recipe Tabs that started without their commands.
