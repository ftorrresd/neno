# zmx is a reference, not a dependency: the worker is Rust on libghostty-vt's C API

The spec asked us to evaluate reusing zmx, a libghostty-based session-persistence tool, before writing our own worker. We don't reuse it:

- It keeps state in memory only, so nothing survives a reboot.
- It is written in Zig against Ghostty's internal Zig module rather than the stable C API.
- It rebuilds the screen with libghostty-vt's text formatter. That loses the inactive screen, images and some modes, whereas the snapshot API keeps them.

The session worker is written in Rust on libghostty-vt's C API, linked statically. zmx remains useful as reference code for daemonizing, the attach loop, deciding which client is in Control, and its test cases.
