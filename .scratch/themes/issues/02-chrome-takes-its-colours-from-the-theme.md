# 02: Chrome takes its colours from the Theme

**Spec:** `.scratch/themes/spec.md`

**What to build:** neno's own window (tab strip, title bar, dialogs, command palette and Control bar) takes its colours from the Theme, so the whole window looks like one piece. Its text stays readable in every Theme.

**Blocked by:** 01 (Bundled Themes colour the terminal), neno-mvp 25 (Title bar and Tabs)

**Status:** resolved

- [x] The active Tab uses the terminal background. The tab strip and title bar use the background shifted slightly toward the foreground, and chrome text uses the foreground.
- [x] Alert markers use the Theme's yellow, and the read-only Control bar uses its blue.
- [x] List selection in dialogs and the command palette uses the selection colours.
- [x] Worked-out text colours are adjusted until they reach at least 4.5:1 contrast (WCAG) against their background.
- [x] CI checks that every bundled Theme's chrome passes the contrast rule.
- [x] Golden images cover a dark Theme, a light Theme and a deliberately low-contrast Theme.

## Comments

- G02 (branch `ticket/G02`) built the chrome colours in `crates/neno-theme` (`Theme::chrome()`, `Chrome`, `ChromeRole`, `MINIMUM_CONTRAST`): active Tab = background; tab strip, title bar and dialogs = background moved 10% toward the foreground; Alert markers = colour 3; Control bar = colour 4 with background or foreground text, whichever reads better; list selection = selection colours; worked-out text is moved in lightness to at least 4.5:1, and a test checks every bundled Theme's chrome passes. Still for this ticket: drawing it, the own title bar and golden images. API: the shared notes `themes-core.md` and `cargo doc -p neno-theme`.

## Comments

- The worked-out chrome (neno-theme `Chrome`, G02) and its use by the widgets (G04, M25's `set_look`) were already in place; this ticket added the shades: text on hovered/pressed Tabs, rows, buttons and banner actions is adjusted to 4.5:1 too (`neno-render` `ui/colours.rs`).
- CI check: `crates/neno-theme/tests/catalogue.rs` (chrome roles) and the unit test `every_bundled_theme_draws_readable_chrome_text` in `crates/neno-render/src/ui/colours.rs` (every text/background pair as drawn), both in `cargo test --workspace` (`ci test`).
- Goldens: `crates/neno-render/tests/golden/ui_chrome_{tokyo_night,catppuccin_latte,low_contrast}.png` (title bar, Alerted/read-only/hovered Tabs, Control bar, command palette selection) and `crates/neno/tests/golden/theme_low_contrast.png` (a real window after `set_look`). The command palette in them is the widget kit's `ListPicker`, not P02's wiring.
- In a low-contrast Theme, text on a hover or button shade can flip from light to dark (or back) to reach 4.5:1; this shows in `ui_chrome_low_contrast.png`.
- Not checked: icons (window buttons, close ×) are not text and are not held to 4.5:1.
- Resolved: merged into integration/all-specs in 75dc45e (branch ticket/T02); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
