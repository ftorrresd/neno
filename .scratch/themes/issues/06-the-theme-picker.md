# 06: The Theme picker

**Spec:** `.scratch/themes/spec.md`

**What to build:** A 'Theme…' command in the command palette lists every Theme and previews each one live in the current window. Esc puts the old Theme back. Enter keeps the new one, for this Host or for all Hosts, and saves it to the config file.

**Blocked by:** 03 (Programs see the Theme), 05 (Per-Host Themes), command-palette 04 (Value steps and Rename)

**Status:** ready-for-agent

- [ ] 'Theme…' opens a value step listing every available Theme, with fuzzy matching.
- [ ] Moving through the list previews each Theme in the current window only. No worker is told about a previewed Theme.
- [ ] Esc restores the previous Theme exactly.
- [ ] Enter asks 'this Host' or 'all Hosts' and writes the `theme` setting at the top level or in the Host's entry, keeping the file's comments and formatting.
- [ ] For an alias-only Host, the picker adds an entry holding just the alias and the Theme. `~/.ssh/config` is never written.
- [ ] Once a Theme is kept, workers receive its colours, and other windows pick it up through the config reload.
- [ ] Tested at the GUI seam: preview frames, Esc restoring an identical frame, and the file contents after Enter.
