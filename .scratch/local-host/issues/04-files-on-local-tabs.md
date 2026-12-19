# 04: Files on local Tabs

**What to build:** Dropping or Shift+dropping files on a local Tab types their own paths, quoted, and copies nothing. An image pasted with Ctrl+Shift+V becomes a Drop on this computer with its path typed. Upload… and Download… aren't offered on Local Host Tabs.

**Blocked by:** 01 (Tracer: neno opens on the Local Host)

**Status:** ready-for-agent

- [ ] Headless window tests: a drop and a Shift+drop type the original path and copy nothing.
- [ ] A pasted image lands in this computer's drops directory and its path is typed.
- [ ] The palette leaves out Upload… and Download… while a local Tab is current.
