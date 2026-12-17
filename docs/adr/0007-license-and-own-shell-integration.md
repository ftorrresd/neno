# neno is MIT OR Apache-2.0, so shell integration is written from scratch

neno is dual-licensed MIT OR Apache-2.0, the usual Rust convention. Ghostty's bash and zsh integration scripts are GPLv3, because they derive from Kitty's, so neno must not copy or adapt them. neno's shell integration is written independently. The underlying techniques are fine to reuse: starting bash with `--posix` and `ENV` set, then emulating the normal startup files; and handing off `ZDOTDIR` for zsh.

libghostty-vt itself is MIT. Every statically linked native library and every embedded font still needs its license reviewed and included in the release notices.
