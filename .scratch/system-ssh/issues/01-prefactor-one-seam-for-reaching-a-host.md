# 01: Prefactor: one seam for reaching a Host

**What to build:** Prefactor. Installing, the bridge, Transfers, the Connection and Releases code in the client core reach a Host through one interface that runs a command on the Host and gives its byte stream, instead of naming russh's connection type. russh is its only implementation for now. Nothing changes for the user.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] Outside the SSH module, no client-core code names russh's connection type.
- [ ] The interface runs a command on the Host with its stdin and stdout, and can be shut down at once; the local-process launcher fits the same interface.
- [ ] Every existing client-core and app test passes unchanged, the container tests included.
