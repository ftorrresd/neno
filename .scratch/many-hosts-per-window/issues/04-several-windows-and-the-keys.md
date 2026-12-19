# 04: Several Windows and the keys

**What to build:** Ctrl+Shift+N (`window.new`) and `neno --new-window` open a Window on the Local Host. `neno --connect HOST` adds a Tab on a new Session to the Window focused last, or opens a new Window. Next and Previous Tab cross Host groups. The Window's title names the visible Tab's Host and title.

**Blocked by:** 02 (Tracer: one Window, two Hosts)

**Status:** ready-for-agent

- [ ] `window.new` exists with Ctrl+Shift+N as its default key.
- [ ] Tests with the fake Desktop: a second Window; `--connect` into the last focused Window and into a new one.
- [ ] Ctrl+PageDown and Ctrl+PageUp move across groups in Tab-row order.
