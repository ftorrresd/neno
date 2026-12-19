# 02: Tracer: one Window, two Hosts

**What to build:** Ctrl+Shift+H opens the host picker inside the current Window, and choosing a Host adds a Tab on a new Session of it there. The Tab row groups Tabs by Host under the Host's name and connection state. A Host's Connection is shared by its Tabs and closed after its last Tab. Prompts appear in the Window that asked.

**Blocked by:** 01 (Prefactor: Windows separate from Connections), local-host 01 (Tracer: neno opens on the Local Host)

**Status:** ready-for-agent

- [ ] `host.choose` is bound to Ctrl+Shift+H and opens the picker as an overlay; its Add host form still works.
- [ ] Group headers show the Host's name, its state, an Alert mark and a "+" (a new Session, until 06).
- [ ] A headless window test shows Tabs of two Hosts in one Window.
- [ ] A Host's Connection closes once no Window shows any of its Tabs.
- [ ] Golden images cover the grouped Tab row; ADR 0020 holds.
