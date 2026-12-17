# 29: Control in the GUI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** When another computer takes Control of a Session, the Tab here becomes read-only and says why, and Control can be taken back with one click or from the command palette.

**Blocked by:** 05 (Control: the latest attach takes it, others are read-only), 16 (Reconnect after a dropped network), 25 (Title bar and Tabs), command-palette 02 (The command palette)

**Status:** ready-for-agent

- [x] A read-only Tab shows a 'Controlled from <computer> — Take back' bar.
- [x] Take back moves Control to this Client, and the bar disappears.
- [x] 'Take back Control' appears in the command palette only in a read-only Tab.
- [x] While the Host is disconnected, typing is disabled and the Tab shows why.
- [x] Golden images cover the read-only bar.

## Comments

- The Control bar reads "Controlled from <computer>" with a "Take back" button at its right end (the widget kit's banner layout), not one line of text with a dash.
- "While the Host is disconnected" is built for a Tab whose terminal channel closed (`SessionEvent::Closed`, tested by killing the Host's bridge processes) and for `SessionEvent::Reconnecting`; the GUI still holds `HostSessions`/`Bridge`, not client-core's reconnecting `connection::Connection` (M16), so it never relinks and Reconnecting is unexercised. Wiring that Connection into the window is left to a later ticket.
- Typing in a read-only Tab is dropped without a message (the bar already says why).
- Golden images cover the Control bar and the disconnected bar in Tokyo Night only; not checked on a real display.
