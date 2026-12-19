# 01: Prefactor: Windows separate from Connections

**What to build:** Prefactor. The app owns Windows and one Connection per Host separately: a Window owns its Tabs, its `WindowUi` and its surface, and a Tab refers to its Host's Connection. Each Window still shows one Host. Nothing changes for the user.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] Every app test and golden image passes unchanged.
- [ ] The app's module docs and diagram describe Windows and Connections as separate.
