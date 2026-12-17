# 36: Alerts

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** When a Session rings the bell or sends a notification sequence, typically an agent asking for attention, neno shows it on the Tab and on the desktop, and remembers it while the Session is detached.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live), 25 (Title bar and Tabs)

**Status:** ready-for-agent

- [ ] The worker turns the bell, OSC 9 and OSC 777 into Alert events, and remembers an Alert raised while nothing is attached.
- [ ] A background Tab shows an Alert marker, and the desktop shows a notification, sent over D-Bus spoken natively with no D-Bus library.
- [ ] The Tab being looked at doesn't raise an extra Alert.
- [ ] A detached Session with an Alert is marked in the new-tab menu.
- [ ] Viewing the Session clears its marker.
