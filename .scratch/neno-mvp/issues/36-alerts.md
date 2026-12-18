# 36: Alerts

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** When a Session rings the bell or sends a notification sequence, typically an agent asking for attention, neno shows it on the Tab and on the desktop, and remembers it while the Session is detached.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live), 25 (Title bar and Tabs)

**Status:** resolved

- [x] The worker turns the bell, OSC 9 and OSC 777 into Alert events, and remembers an Alert raised while nothing is attached.
- [x] A background Tab shows an Alert marker, and the desktop shows a notification, sent over D-Bus spoken natively with no D-Bus library.
- [x] The Tab being looked at doesn't raise an extra Alert.
- [x] A detached Session with an Alert is marked in the new-tab menu.
- [x] Viewing the Session clears its marker.

## Comments

- The desktop notification is verified against a real session bus (dbus-broker on WSLg, `NENO_DISPLAY_TESTS=1 cargo test -p neno --lib dbus`: the test owns `org.freedesktop.Notifications` and checks the call), not against a real notification service: WSLg has none. GNOME and KDE showing it is unverified (manual release checklist).
- Clicking a notification doesn't focus the window yet (no actions are offered).
- Container test `alerts_while_detached_on_<distro>` (crates/neno-client-core/tests/alerts.rs) ran on almalinux_9, centos_7 and ubuntu_24_04; the other three distros not run here.
- libghostty-vt drops an OSC string of about 2 KiB or more, and leaves C0 controls out of one, so longer notification texts raise no Alert at all.
- Bells within 1 s of the last one that raised an Alert raise none (a program ringing in a loop); notifications are not throttled, but a newer one for the same Session replaces the one shown.
- A Tab counts as looked at when it is the active Tab and its window has the keyboard focus; the active Tab of an unfocused window gets the marker and the notification, and loses the marker when the window is focused.
- Resolved: merged into integration/all-specs in 3ff1800 (branch ticket/M36); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
