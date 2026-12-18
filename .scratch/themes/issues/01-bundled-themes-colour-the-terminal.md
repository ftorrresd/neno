# 01: Bundled Themes colour the terminal

**Spec:** `.scratch/themes/spec.md`

**What to build:** neno ships about 40 Themes from 11 well-known families and starts in Tokyo Night. Setting `theme` in the config file repaints every Tab at once, scrollback included. Every bundled Theme's source and licence is recorded (ADR 0015).

**Blocked by:** neno-mvp 19 (Config file and Workspace state), neno-mvp 22 (Terminal fidelity and golden images)

**Status:** resolved

- [x] A Theme holds a name, background, foreground and cursor colours (optional cursor-text colour), any of the 256 terminal colours (unset ones keep the standard xterm values), selection colours, and an optional light/dark value.
- [x] Dracula, Tokyo Night, Rosé Pine, Catppuccin, Gruvbox, Everforest, Kanagawa, One, GitHub, Solarized and Nord, about 40 Themes in all, are generated at build time from pinned commits of their official sources. Tokyo Night comes from the MIT VS Code original, and Nord ships dark only.
- [x] Each bundled Theme's source, commit and licence are recorded and appear in the licence notices. CI fails on any Theme without a record.
- [x] Tokyo Night is the default. The top-level `theme` setting names another Theme, and saving it repaints every Tab, scrollback included, without reconnecting.
- [x] Theme colours become the replica terminals' default colours, and colours set by programs still show on top.
- [x] A bold-brightening setting, off by default, makes bold text in colours 0–7 use colours 8–15.
- [x] Golden images: Tokyo Night, Catppuccin Latte, and bold brightening on and off.

## Comments

- G02 (branch `ticket/G02`) built the display-free core in `crates/neno-theme`: the Theme model (all 256 colours with xterm defaults, cursor, optional cursor-text, selection, light/dark from Ghostty's brightness rule unless stated), and 39 bundled Themes generated at build time by `build.rs` from upstream files vendored at pinned commits (SHA-256 checked), Tokyo Night the default; every Theme's source, commit and licence are in `licenses/themes/` and `licenses/README.md`, and `cargo test -p neno-theme` fails on a missing record. Tokyo Night Moon and Day are not bundled: they exist only in the Apache-2.0 neovim port, so the MIT VS Code original's Night, Storm and Light are. Still for this ticket: the `theme` setting, replica default colours, repaint, bold brightening, golden images. API: the shared notes `themes-core.md` and `cargo doc -p neno-theme`.
- T01 (branch `ticket/T01`): the top-level `theme` (a bundled Theme's name, any case; a name no Theme has is an error with a suggestion, so the last good Theme stays and the window title says so) and `bold-is-bright` (off by default) in the config file, its schema (bundled names as examples) and the configuration skill. Saving the file applies them to every open window through P01's reload (`Connection::configure` → `set_look`): the Theme's colours become each replica's default colours and the workers' presentation facts, and the window is redrawn without reattaching. Tests: `crates/neno-client-core/tests/config_theme.rs`, `crates/neno-render/tests/bold_is_bright.rs`, Seam 2 in `crates/neno/tests/connection.rs`, `neno config check` in `config_cli.rs`.
- A window has only one Tab until neno-mvp 25: the switch loops over every Tab, but only one Tab was tested.
- Scrollback is verified by growing the window, which brings scrolled-off rows back into view (there is no way to scroll back yet; neno-mvp 23 adds one); libghostty-vt resolves colours when drawing, so every row takes the new defaults.
- Only bundled Themes can be named: themes 04 must add the themes folder to `CheckContext` and to `Look::from_config`.
- Presentation facts are already sent when the config file's Theme changes (themes 03 owns testing them at Seam 1, and the colour-scheme report).
- Bold brightening off is the default, so its golden image is the Tokyo Night one (`theme_tokyo_night.png`, checked with `bold-is-bright = false`); `bold_is_bright_on.png` is the other.
- The Theme's cursor-text and selection colours are in the model but not drawn yet: libghostty-vt has no default-colour option for them, so the renderer must apply them (selection with neno-mvp 24; today a block cursor's text takes the cell's background and selection swaps foreground and background).
- Not exercised on a real display: the Theme tests and golden images draw into a headless surface.
- Resolved: merged into integration/all-specs in f7aad35 (branch ticket/T01); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
- Fix pass 7f55a47 (merged in 11c5e9e): a `theme` naming no Theme is a warning, and the default Theme draws (`connection::a_missing_theme_draws_the_default_one_and_the_window_shows_why`); the T01 comment that it is an error keeping the last good Theme no longer holds.
- Validation (564e0fc, f833a0f): `connection::a_saved_theme_repaints_a_background_tab_scrollback_included` covers more than one Tab.
