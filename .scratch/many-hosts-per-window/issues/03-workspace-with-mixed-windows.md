# 03: Workspace with mixed Windows

**What to build:** Quitting and starting neno restores each Window with its Tabs of every Host, in order. A Workspace file written by a neno with one window per Host comes back as one Window per old window.

**Blocked by:** 02 (Tracer: one Window, two Hosts)

**Status:** ready-for-agent

- [ ] The Workspace file's new format records Windows, each with its Tabs in order and each Tab's Host and Session.
- [ ] An old-format file is converted; a file of a newer format is still not read.
- [ ] Client-core and app tests cover both.
