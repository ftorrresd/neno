# Release checklist: neno on real desktops

Automated tests can't see everything a desktop does. Before a release is
published, someone runs this checklist on real AlmaLinux 9 desktops and
records the results in `docs/releases/<release-id>.md`.

## What is already automated

`cargo xtask ci display` (CI job `display`) runs neno-platform's display
tests, and neno's own against a container Host, in the AlmaLinux 9 display
image (`tools/images/display-almalinux-9`):

| Test | Display server | Covers |
|---|---|---|
| `x11_input` | own Xvfb, XTEST | physical keys and their side, Kitty reports, US International dead keys, a compose sequence with and without an input method (XIM), buttons, the wheel, a drag (press, every move, release) |
| `x11_drop` | own Xvfb, XDND source | files dragged onto a window, comment lines, `file://localhost/`, other schemes dropped |
| `x11_expose` | own Xvfb, a window over it | a window uncovered without a compositor is repainted whole, though nothing in it changed |
| `x11_image_paste` | own Xvfb, `CLIPBOARD` owner | a PNG pasted, other image types refused, text preferred over an image |
| `wayland_smoke` | Weston (X11 backend) in its own Xvfb, XTEST, wl-clipboard, a winit drag source | a German layout, a dead key and a compose sequence, text pasted from and copied to another Wayland client, a PNG pasted, files dropped by another Wayland client |
| `clipboard` | Xvfb | clipboard and primary selection round trips |
| `display` | Xvfb and headless Weston | a window opens, presents a frame, stays idle |
| neno's `display` (`--test neno-display`) | Xvfb and headless Weston, a container Host | the app's window on a live Session: typing, a resize, no redraws while idle; `neno --connect` with an ssh-agent, a config reload, killing it leaves the Session |

`cargo xtask smoke DIR` (part of `ci release`) runs the packaged Client under
Xvfb and headless Weston and records every library it loads.

What those can't reach is below: GNOME's and KDE's own compositors, a
real input method, the desktop's clipboard, file managers, notifications,
window management, and a person looking at the result.

## Setup

Three desktops, each a fresh AlmaLinux 9 install (a VM is fine), with the
release's `neno` binary copied to `~/bin` and nothing else of neno installed:

- **GNOME Wayland**: the default "Workstation" install, the default session.
- **GNOME X11**: the same machine, "GNOME on Xorg" chosen at the login
  screen (gear icon).
- **KDE**: EPEL's `@"KDE Plasma Workspaces"`, the Plasma (Wayland) session.
  Run the checklist on Plasma (X11) as well when the install offers it, and
  write that down in the notes.

A Host to connect to: any Linux machine with SSH (an AlmaLinux 9 VM, or a
container Host from `crates/neno-test-hosts`), with a password account and
a key account, reachable as `testhost` in `~/.ssh/config`. A second Host
(`otherhost`) for the per-Host Theme. A `~/.config/neno/config.toml` with:

```toml
[hosts.testhost]

[hosts.otherhost]
theme = "Gruvbox Dark"

[recipes.smoke]
host = "testhost"

[[recipes.smoke.tabs]]
name = "fails"
commands = ["true", "false"]
```

Input methods: on GNOME, add "Chinese (Intelligent Pinyin)" (`ibus-libpinyin`)
and a second layout, German, in Settings → Keyboard; on KDE, the same
layout in System Settings → Keyboard and `fcitx5` with Pinyin if packaged,
else ibus. Turn on a Compose key (GNOME Tweaks → Keyboard → Compose Key:
Right Alt; KDE: Keyboard → Advanced → Compose key position).

## Recording

`cargo xtask checklist new <release-id>` writes `docs/releases/<release-id>.md`:
a row per item below and a column per desktop. Fill each cell with `pass`,
`fail` or `n/a`, and say what happened in the notes of every `fail` and
`n/a`. `cargo xtask checklist check` (and `cargo test -p xtask`) fails while
a results file has an empty cell or an item the checklist no longer has. A
`fail` doesn't block a release by itself: the notes link the issue filed for
it, and the release notes mention it.

## Items

Each item names the tickets whose behaviour it checks. Do them in order:
later items reuse the windows and Sessions of earlier ones.

### S1. Doctor

`neno --doctor` names the display server and finds every display library it
lists (none missing). `neno config check` reports no problems.

### S2. First window

`neno --connect testhost` opens a window within a second or two (the first
time includes installing `neno-server`, ticket 14). The window has neno's
own title bar in the Theme's colours, the Host name and one Tab, and no
title bar or frame from the desktop (tickets 21, 25). The shell's prompt is
there; typing works; `ls --color` has colours.

### S3. Window management

Drag the title bar: the window moves. Drag each edge and corner: it
resizes, with the right cursor, and the Session follows the size (`tput
cols lines`). Double-click the title bar, then the maximise button:
maximised and back. Minimise, then bring it back from the dock/task bar.
Right-click the title bar: the desktop's window menu (GNOME Wayland, KDE;
on X11 nothing happens, a known winit gap). Super+Left/Right tiling works
(ticket 25).

### S4. One window per Host

With the window open, run `neno --connect testhost` again in another
terminal: no second window; the first one comes to the front (GNOME X11,
KDE X11) or asks for attention (Wayland). Ctrl+Shift+H opens the Host picker
inside the window; choosing `otherhost` adds a Tab of it there, under a
header of its own (ticket 26; many-hosts-per-window 02).

### S5. Scale

Set the display scale to 200%, then 125% (GNOME Wayland: Settings → Displays,
"Fractional Scaling" on; KDE: Display Configuration). The window keeps its
size on screen, text is sharp, the title bar's buttons are hit where they
are drawn.

### K1. Keys

In the Session: `cat -v`, then type letters, Shift+letters, digits, F1–F12,
arrows, Home/End/PgUp/PgDn, Ctrl+Left, Alt+x, Ctrl+Alt+x, Enter, Backspace.
Each shows what xterm would send. Ctrl+C stops `cat`. In `vim`, Ctrl+V
starts visual-block mode (neno never takes Ctrl+V, ticket 34). Hold a key:
it repeats (ticket 23).

### K2. Layouts

Switch to the German layout with the desktop's switcher (Super+Space on
GNOME): `z` and `y` swap, `ö`/`ü`/`ß` type, AltGr+q gives `@`. Switch back
while neno has the focus: the next key follows the new layout.

### K3. Dead keys and compose

With US International (or German's dead keys): `'` then `e` gives `é`;
`'` then Space gives `'`. Compose, `o`, `c` gives `©`. Nothing is sent to
the Session for the keys inside a sequence (`cat -v` shows only the
result).

### K4. Input method

Switch to Pinyin: type `nihao`. The text being composed shows at the
terminal's cursor, underlined, and the candidate window opens next to the
cursor (not at a corner of the screen). Space commits `你好`, which reaches
the Session once. In a password dialog (item E1) the input method is off.

### M1. Mouse

In `vim` with `:set mouse=a`, click to move the cursor, drag to select,
wheel to scroll. In `htop`, click a column header. Without mouse tracking,
the wheel scrolls back through scrollback and typing returns to the live
screen; Shift+click selects even in `vim` (ticket 23).

### C1. Text clipboard

Select text in neno with the pointer (drag; double-click a word;
triple-click a line); Ctrl+Shift+C; paste into the desktop's text editor:
the same text. Copy text in the editor; Ctrl+Shift+V in neno: it arrives
(bracketed in `bash`, a multi-line paste doesn't run line by line).
Middle-click pastes the primary selection in both directions (ticket 24).

### C2. Copy from a program

In the Session: `printf '\e]52;c;%s\a' "$(printf 'from osc52' | base64)"`,
then paste in the editor: `from osc52`. With `clipboard-write = false` in the
Host's entry it doesn't change the clipboard (ticket 24).

### C3. Pasting a screenshot

Take a screenshot to the clipboard (GNOME: Print Screen, select an area,
"Copy to clipboard"/Ctrl+C; KDE: Spectacle, Copy to Clipboard). Ctrl+Shift+V
in neno at a prompt: a `screenshot-<time>.png` Drop is made on the Host and
its path typed; `file <path>` says PNG image data with the right size.
Copy text again: Ctrl+Shift+V pastes text, not an image (ticket 34).

### D1. Dropping files

Drag a file, then two files, one with a space in its name, from Files
(GNOME) or Dolphin (KDE) onto a Tab at a prompt: they become Drops on the
Host and their paths are typed, quoted where needed and followed by a space,
never Enter. Switch Tabs while a large file is still copying: the path still
goes to the Tab it was dropped on. Drop a folder: neno asks first, then
Drops it whole (ticket 33).

### D2. Shift+drop uploads

Hold Shift while letting go of a file over a Tab at a prompt in `~/tmp`:
the file is uploaded into `~/tmp`, with a progress toast; a second Shift+drop
of the same file asks before overwriting (ticket 35).

### E1. Logins

To a password account: a password dialog, the password drawn as bullets.
Wrong password: asked again with an error. To a key with a passphrase: the
passphrase dialog. To an account with keyboard-interactive (a one-time code,
e.g. `google-authenticator` PAM): one dialog per round (ticket 27).

### E2. Host keys

To a Host never seen: the fingerprint dialog; nothing connects before
"Trust". Change the Host's key (`ssh-keygen -A` after removing
`/etc/ssh/ssh_host_*`): the window is blocked, shows both fingerprints and
the `ssh-keygen -R <host>` advice, and connects only after the explicit
trust step (ticket 27).

### E3. Connection states

The title bar shows "connecting", "authenticating", "installing" (first
connection to a Host), then nothing. Cut the network (unplug, or
`podman pause` the container Host): within the heartbeat time a
"reconnecting" banner, typing refused; restore it: the Session comes back
without a new login, the screen up to date. A Host that refuses the login
shows "needs authentication" with a button that asks again (ticket 27).

### E4. Updates, Move and Recovery

On a Host with Sessions on an older `neno-server` Release: the Update
question when the window opens, once. Reboot the Host while a Session ran
`top`: on reconnecting, the Session comes back Recovered, under a banner,
with its screen and a new prompt in its last directory (tickets 28, 30).

### E5. A Session left detached overnight is still there and attaches with its shell

In the evening, note `echo $$` in a Session on `testhost`, run
`vim notes.txt` there and close the window (the Host keeps running; the
laptop may sleep). The next morning, `neno --connect testhost`: the Session
is listed as running and unattached, not Interrupted or Ended; attaching
shows vim's screen as it was, and `:q` gives back the same shell (`echo $$`
prints the same PID). No test waits that long with a single idle timer
(MVP 06).

### N1. Alerts and notifications

In a Tab you're not looking at (another Tab in front): `sleep 3; printf '\a'`.
The Tab gets the Alert marker and the desktop shows a notification (GNOME
Shell banner; Plasma popup) naming the Session. Same for
`printf '\e]9;hello\a'` and `printf '\e]777;notify;Title;Body\a'`. Looking at
the Tab clears the marker. With the Tab in front and the window focused,
nothing is shown (ticket 36).

### N2. Recipe failures

Open the `smoke` Recipe (command palette, "Open recipe smoke"); approve the
commands. `false` fails: the Tab gets an Alert and the desktop a
notification saying which command failed (recipes 06, 08).

### T1. Per-Host Themes

`otherhost`'s window is drawn in Gruvbox Dark, title bar, Tabs and dialogs
included; `testhost`'s in the default Theme. Edit the file: both windows
follow within a second (themes 05).

### T2. Theme picker

Command palette (Ctrl+Shift+P), "Theme…": moving through the list previews
each Theme in this window only; Esc restores the previous one exactly.
Choose one, Enter, "this Host": the Host's entry in `config.toml` gets
`theme = "…"`, comments kept; "all Hosts" writes the top-level `theme`, and
the other window follows (themes 06).

### Q1. Quitting

Close each window with its close button and with the desktop (Alt+F4; the
dock's "Quit"): the Sessions keep running on the Host (`neno --connect`
again shows them). `neno` leaves no process behind.
