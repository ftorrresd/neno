# 04: Your own Themes

**Spec:** `.scratch/themes/spec.md`

**What to build:** Users can add Themes as neno TOML files or as Ghostty theme files exactly as downloaded, in a themes folder next to the config file. Saved Themes apply immediately, and mistakes are reported without breaking the window.

**Blocked by:** 02 (Chrome takes its colours from the Theme), neno-mvp 20 (Configuration skill for coding agents)

**Status:** ready-for-agent

- [ ] A themes folder next to the config file holds user Themes. A `.toml` file is a neno Theme named after the file without the extension. Any other file is read as a Ghostty theme file named after the whole file name.
- [ ] Names compare case-insensitively, and a user Theme replaces a bundled Theme with the same name.
- [ ] TOML Themes may name chrome colours explicitly, used as given, and may state light or dark.
- [ ] Ghostty files are read unchanged: `palette`, `background`, `foreground`, `cursor-color`, `cursor-text`, `selection-background` and `selection-foreground`. Other keys are ignored with a warning.
- [ ] Saved Theme files are reloaded and applied. An invalid file keeps the last good Theme and shows the error in the window.
- [ ] `neno config check` validates Theme files with line numbers, and warns when explicit chrome colours fall below 4.5:1 contrast.
- [ ] `neno config schema` covers the TOML Theme format, and the configuration skill teaches agents to write Themes (CI checks the examples).

## Comments

- G02 (branch `ticket/G02`) built the file side in `crates/neno-theme`: the TOML Theme reader (`[palette]`, `[chrome]` used as given, `appearance`, errors with line numbers, warnings on line for stated chrome text below 4.5:1), the Ghostty theme file reader (other keys ignored with line-numbered warnings; X11 colour names are not read), `read_themes_folder` and `theme_file_name` (`.toml` → name without extension, else the whole file name), `ThemeCatalogue` (case-insensitive names, user Themes replace bundled ones) and `toml_theme_schema()` (JSON Schema). Still for this ticket: watching and reloading, showing errors in the window, wiring `neno config check`/`schema`, the configuration skill. API: the shared notes `themes-core.md` and `cargo doc -p neno-theme`.
