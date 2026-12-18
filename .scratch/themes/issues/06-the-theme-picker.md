# 06: The Theme picker

**Spec:** `.scratch/themes/spec.md`

**What to build:** A 'Theme…' command in the command palette lists every Theme and previews each one live in the current window. Esc puts the old Theme back. Enter keeps the new one, for this Host or for all Hosts, and saves it to the config file.

**Blocked by:** 03 (Programs see the Theme), 05 (Per-Host Themes), command-palette 04 (Value steps and Rename)

**Status:** resolved

- [x] 'Theme…' opens a value step listing every available Theme, with fuzzy matching.
- [x] Moving through the list previews each Theme in the current window only. No worker is told about a previewed Theme.
- [x] Esc restores the previous Theme exactly.
- [x] Enter asks 'this Host' or 'all Hosts' and writes the `theme` setting at the top level or in the Host's entry, keeping the file's comments and formatting.
- [x] For an alias-only Host, the picker adds an entry holding just the alias and the Theme. `~/.ssh/config` is never written.
- [x] Once a Theme is kept, workers receive its colours, and other windows pick it up through the config reload.
- [x] Tested at the GUI seam: preview frames, Esc restoring an identical frame, and the file contents after Enter.

## Comments

- "Esc restores the previous Theme exactly": Esc steps back one level (the "this Host / all Hosts" question → the Theme list → the palette's results), as every value step does; the kept Theme is back as soon as the list is left, and the frame after closing equals the one before, pixel for pixel.
- Choosing "All Hosts" in a window whose Host has its own Theme writes the top-level `theme`, and that window keeps its Host's Theme (the answer says so: "lab keeps its own Theme, X").
- Fuzzy matching now ignores accents (neno-commands `search`), so "rose" finds "Rosé Pine" and "frappe" "Catppuccin Frappé"; this applies to the whole palette.
- A new top-level `theme` goes above the first table, so a comment written directly above that table stays with the table (toml_edit's decor), below the new key.
- "Workers are told" is checked through the Session's `session.json` presentation record on a local Host; the container Seam 1 scenarios for keeping vs previewing are themes 03's (`neno-server/tests/themes.rs`).
- Resolved: merged into integration/all-specs in f3d2cad (branch ticket/T06); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
