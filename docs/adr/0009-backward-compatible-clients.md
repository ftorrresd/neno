---
status: accepted
---

# Newer Clients work with older neno-server releases

Amended by ADR 0018: neno installs its own Release on a Host without asking, and an Update means new Sessions run on the newer Release.

The original design (FR-004) required the Client and `neno-server` to be the exact same release. Every Client upgrade would then strand the live Sessions on each Host, unless the user kept the old Client around. Instead, a newer Client works with older `neno-server` releases, and asks before Updating a Host.

## Rules

- **Supported range.** Each Client release declares the oldest `neno-server` release it supports. That floor usually stays put. A Client release that makes a breaking change raises it, and Hosts below the floor must be Updated before they can be used.
- **Additive protocol.** Within the supported range, protocol changes only add things. The Client turns features on or off based on the capabilities the server announces.
- **Each Session keeps its Release.** Releases are installed side by side. Each Session runs on, and is served by, the `neno-server` Release that started it, so a Connection may talk to several Releases on one Host at once. A newer Release never has to understand an older Session's internals.
- **Screen sync across Releases.** libghostty-vt's binary snapshot format may change between releases. When a Session's Release and the Client use different formats, the server sends the screen and scrollback as plain terminal output (libghostty-vt's formatter) instead. Two things are lost: whatever sits behind a full-screen program open at attach time, and inline images. Live output after that is exact.
- **Update prompt.** When a Client connects to a Host whose newest Release is older than its own, it asks whether to Update.
  - Updating installs the new Release next to the old one. Running Sessions stay on their Release, new Sessions use the new one, and each older Session offers a Move.
  - Declining keeps everything, new Sessions included, on the old Release. The question comes back once per Host per Client release. There is a "don't ask again for this Host" option and an "Update neno-server" command.
  - A Host below the Client's floor must be Updated. Its older Sessions are listed but cannot be attached.
- **Interrupted Sessions** Recover onto the newest installed Release automatically, because their programs are already gone.
- **Cleanup.** A Release is deleted from a Host once no Session uses it.
- **Older Clients.** A Client older than a Host's newest Release uses its own Release for its own new Sessions. It lists the newer Sessions as needing a newer neno.

## Consequences

- The bridge protocol needs capability negotiation. CI needs a compatibility matrix that tests each Client against both its oldest and its newest supported server.
- The formatter-based screen sync must ship in the very first `neno-server` release, because later Clients will depend on old servers offering it.
