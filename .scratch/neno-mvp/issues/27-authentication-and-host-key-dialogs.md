# 27: Authentication and host-key dialogs

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Every prompt the SSH layer can raise has a dialog, and every window shows its connection state, so the user always knows what's happening.

**Blocked by:** 12 (Password, keyboard-interactive and certificate logins), 16 (Reconnect after a dropped network), 26 (One window per Host, and the host picker)

**Status:** ready-for-agent

- [ ] Password and key-passphrase dialogs work.
- [ ] Keyboard-interactive prompts show each round, and a reconnect that needs a fresh one-time code asks again.
- [ ] A new host key shows its fingerprint and needs explicit acceptance.
- [ ] A changed host key blocks the window, offers an explicit trust step, and shows the `ssh-keygen -R <host>` advice when it applies.
- [ ] Each window shows its connection state (connecting, authenticating, installing, connected, reconnecting, needs authentication, failed).
- [ ] Installation errors (noexec, full disk, noisy login scripts and the rest) appear with their explanations.

## Comments

- G04 (groundwork, branch `ticket/G04`): the dialog widgets are in `crates/neno-render/src/ui/` and need only wiring to the `Prompter` and `KnownHosts`. `Dialog` takes a title, wrapped body, a monospace detail block (fingerprints, `ssh-keygen -R` advice), labelled fields (`TextField::secret()` for passwords and one-time codes: zeroised, drawn as bullets, IME off, redacted `Debug`, `take_field_text`), an error line, and default/cancel buttons; Tab/Shift+Tab, Enter, Escape and Space work, and `WindowUi` makes it modal (it takes every key except paste, blocks the Tabs and the terminal, and asks the IME off for passwords). `Banner` (Info, Warning, Control, with buttons) shows a window's connection state under the title bar. Golden images: `tests/golden/ui_dialog_*`, `ui_banners_*`, `ui_window_dialog_tokyo_night`. Still to do here: the auth flows themselves, each round of keyboard-interactive prompts as a new `Dialog`, installation error text, and Seam 2 tests. API notes: `notes/widgets.md`. No boxes ticked.
