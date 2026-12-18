# V3: live walkthrough (local Client and server)

Branch `validate/walkthrough`, HEAD: see the round-3 commits below, with
`integration/all-specs` at `564e0fc` merged in. The final run below is on the merged tree.

## What it is

- Test target `crates/neno/tests/walkthrough/` (`main.rs`: the steps; `x11.rs`: private Xvfb, XTEST keys and pointer,
  root-window screenshots to PNG, an XDND drag source, a `CLIPBOARD` owner). It is gated by `NENO_WALKTHROUGH_TESTS=1`,
  `NENO_DISPLAY_TESTS=1` and `NENO_CONTAINER_TESTS=1`.
- Run it with `cargo xtask ci walkthrough [--distro NAME]... [--screens DIR]` (`xtask/src/walkthrough.rs`). It builds the static
  `neno-server`, the older Release (`0.1.0-0.older`, another snapshot format) and `cargo build --release -p neno` with
  `NENO_EMBED_SERVER`, so the Host install is the real embedded one. The run uses Xvfb and podman on this machine.
  It is documented in AGENTS.md next to `ci display`, in the worktree only. `NENO_WALKTHROUGH_ONLY=1,9` runs only the
  listed steps, and `NENO_WALKTHROUGH_STEPS=N` stops after step N.
- The real `neno` binary runs with a private `HOME` and `XDG_RUNTIME_DIR` (no `~/.ssh/config`, agent or known_hosts). It
  starts at the host picker, adds the Host through the Add host form with a key file, and trusts the key in neno's dialog.
- Checks use what the Host shows: `neno-server session list --json`, `session export` (the saved screen) and files. There are
  also local files (config.toml, known_hosts, Workspace, Downloads) and pixel probes of the screenshots (Theme colours).

Final run (round 3, after the fixes): `cargo xtask ci walkthrough --distro almalinux-9 --distro ubuntu-24.04 --distro centos-7`.
Every step passed on all three distros and it exited 0. Steps 10 and 13 are hard checks now, and there are no soft failures left.

## Results

Screenshots were written to `screens/<distro>/NNx-what.png` (not committed), several per step; `NNz-done.png` is the last one. I looked at each screenshot. The names below refer to them.

| Step | almalinux-9 | ubuntu-24.04 | centos-7 | Screenshots, notes |
|---|---|---|---|---|
| 01 First start: picker → Add host (key file) → host-key dialog → Trust → install → Session → echo | pass | pass | pass | `01a-host-picker`, `01b-add-host-form`, `01c-host-key-dialog`, `01d-done`. "Don't connect" has the focus in the key dialog; the test presses Left, then Enter. |
| 02 Tabs: new Tab, rename (palette), switch, close (Session keeps running), bring back from the palette's Session list | pass | pass | pass | `02a`–`02e` |
| 03 Network cut → Reconnecting banner → restore → same screen, typing works | pass | pass | pass | `03a-reconnecting-banner` (the banner appears within 30 s, from the heartbeat), `03b-restored` |
| 04 Worker killed (SIGKILL) → Recovered: saved screen + banner, new shell in /tmp/wt4, nothing rerun | pass | – | – | `04b-recovered`. The banner says "neno-server stopped" for a SIGKILL. |
| 05 Ctrl+Shift+Q → start again → window and Tabs back | pass | – | – | `05a-quit`, `05b-done` |
| 06 XDND drop → path typed, no Enter; Shift+drop → Transfer into cwd; `neno get` → Downloads; overwrite question → Keep both | pass | – | – | `06a`–`06e` |
| 07 Palette: open, search, run "New tab", recent list; Upload… (2 steps) and Download… | pass | – | – | `07a`–`07g`. The recent item is checked in workspace.json. In `07c-recent`, "New tab" is first, but it is first by default anyway. |
| 08 Theme picker preview → Esc restores → choose (saved to config.toml); per-Host `theme` edit reloads | pass | – | – | `08b-preview`, `08c-escape-restored`, `08e-per-host-theme` (Solarized Light). The first Esc returns to the palette list, so the test presses Esc twice. |
| 09 Recipe with 2 Tabs → approval → Run → commands typed; "Run Recipe commands again"; an edited Recipe (new Tab) asks again | pass | – | – | `09b-approval`, `09c-ran`, `09e-ran-again`, `09f-asks-again` |
| 10 Host on older Release (+ a Session on it) → Update question → Update → new Release installed, older Session still running; the window under the closed one is repainted | pass | – | – | `10b-update-question`, `10c-updated`, `10d-uncovered` (clean since round 3). |
| 11 Second Client (headless client core) attaches → window read-only with "Controlled from observer" → keys don't reach → Take back Control → typing works | pass | – | – | `11b-read-only`, `11c-control-back`. One flake during development: the pre-step typing didn't arrive right after step 10's window closed. It passed on 3 later runs. |
| 12 Bell + OSC 9 in a background Tab marks it | pass | – | – | `12a-background-tab-marked` (dot on "alpha"). Checked by screenshot only. The D-Bus notification isn't sent: no session bus under the test, which is expected. |
| 13 Clipboard: drag-select + Ctrl+Shift+C, Ctrl+Shift+V; three clicks; paste a PNG → Drop and its path typed | pass | – | – | `13a-dragged`, `13b-selected` (three clicks), `13c-pasted-text`, `13d-pasted-image` |

## Failures and diagnoses (fixed in round 3)

1. **Step 10: no full repaint when uncovered (X11 without a compositor).** A product bug. An Expose came as a
   redraw with nothing changed, so the damage was empty and `Window::present` returned early. Fixed in commit
   `ade247e` (`crates/neno-platform/src/repaint.rs`): a redraw the window didn't ask for, a resize, a scale or focus
   change, or the window shown again puts the whole next frame on screen. New display test `x11_expose` (own Xvfb;
   in `ci display`). Step 10 now fails if the uncovered window keeps the closed window's pixels. `10d-uncovered` is clean.
2. **Step 13: the drag selected nothing.** Not a product bug, and not XTEST. The walkthrough pressed 3 pixels into the
   window, on its resize edge (the first 6 pixels), so the press started a window resize, not a selection (which
   does nothing without a window manager). `x11_input` now drags through XTEST and checks the press, every move and
   the release arrive. Seam 2 (`tests/clipboard.rs`) already selected by drag. Commit `280e92a`: step 13 drags from inside the
   first cell and fails if nothing gets pasted. `13a-dragged` shows "copyme-42" selected. No checklist item was needed.

## Left out or limited

- Step 12 checks the Tab marker by screenshot only; the walkthrough has no pixel test for it.
- Step 11 uses the headless client core as the second Client, which the brief allows.
- Round 3 changed product code once: the full repaint (step 10).
- No containers are left behind. The `/tmp/neno-*` folders now in /tmp are not from this walkthrough: its homes are tempdirs
  named `neno-walkthrough-*` and are removed.
