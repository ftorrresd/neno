# 27: Authentication and host-key dialogs

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Every prompt the SSH layer can raise has a dialog, and every window shows its connection state, so the user always knows what's happening.

**Blocked by:** 12 (Password, keyboard-interactive and certificate logins), 16 (Reconnect after a dropped network), 26 (One window per Host, and the host picker)

**Status:** resolved

- [x] Password and key-passphrase dialogs work.
- [x] Keyboard-interactive prompts show each round, and a reconnect that needs a fresh one-time code asks again.
- [x] A new host key shows its fingerprint and needs explicit acceptance.
- [x] A changed host key blocks the window, offers an explicit trust step, and shows the `ssh-keygen -R <host>` advice when it applies.
- [x] Each window shows its connection state (connecting, authenticating, installing, connected, reconnecting, needs authentication, failed).
- [x] Installation errors (noexec, full disk, noisy login scripts and the rest) appear with their explanations.

## Comments

- G04 (groundwork, branch `ticket/G04`): the dialog widgets are in `crates/neno-render/src/ui/` and need only wiring to the `Prompter` and `KnownHosts`. `Dialog` takes a title, wrapped body, a monospace detail block (fingerprints, `ssh-keygen -R` advice), labelled fields (`TextField::secret()` for passwords and one-time codes: zeroised, drawn as bullets, IME off, redacted `Debug`, `take_field_text`), an error line, and default/cancel buttons; Tab/Shift+Tab, Enter, Escape and Space work, and `WindowUi` makes it modal (it takes every key except paste, blocks the Tabs and the terminal, and asks the IME off for passwords). `Banner` (Info, Warning, Control, with buttons) shows a window's connection state under the title bar. Golden images: `tests/golden/ui_dialog_*`, `ui_banners_*`, `ui_window_dialog_tokyo_night`. Still to do here: the auth flows themselves, each round of keyboard-interactive prompts as a new `Dialog`, installation error text, and Seam 2 tests. API notes: `notes/widgets.md`. No boxes ticked.

## Comments

- Each Host window now holds the client core's reconnecting `connection::Connection` (M16) and its Tabs relink by themselves; M21's "Reconnecting comes with a later version" notice is gone. Tested with a killed local bridge (`tests/login.rs`) and a cut container network (`tests/login_hosts.rs`).
- Dialogs and states are tested headless (Seam 2) and against AlmaLinux 9 only (`login_hosts`, in `CONTAINER_TESTS`); never seen on a real display.
- New Seam 2 goldens weren't added: G04's `ui_dialog_password_*`/`ui_dialog_host_key_*` cover the dialog look; `palette_host_not_connected.png` was updated (the title bar now says "· connecting").
- A full disk isn't tested here (noexec and a noisy `.bashrc` are); every `InstallError` reaches the window through the same path with its own text.
- Connection banner text is one line (ellipsised); the full explanation is in the notice while no Tab is shown, and on stderr.
- Resolved: merged into integration/all-specs in 8e1ad90 (+bc5e0cf fmt) (branch ticket/M27); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Fix pass 2ba5630 (merged in 11c5e9e): the window's dialog has one owner; `login::a_dialog_opened_over_a_login_question_waits_for_its_answer`, `a_dialog_pushed_aside_by_the_login_comes_back_and_later_dialogs_keep_their_purpose`.
