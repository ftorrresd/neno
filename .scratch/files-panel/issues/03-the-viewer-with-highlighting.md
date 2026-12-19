# 03: The viewer with highlighting

**What to build:** Clicking a file shows it read-only in the Panel, with syntax highlighting in the Window's Theme colours. Binary files and files over 5 MiB offer Download instead.

**Blocked by:** 01 (Tracer: the menu button and Files)

**Status:** ready-for-agent

- [ ] A new bridge request reads a file in chunks from an offset; a NUL byte in the first 8 KiB marks it binary.
- [ ] syntect with its pure-Rust regex engine and default grammars picks a grammar by file name and first line, coloured from the Theme.
- [ ] Golden images of a Rust and a Python file in two Themes.
- [ ] syntect, fancy-regex and the grammars have entries in `licenses/`; `ci perf` keeps the Client within its 50 MiB budget.
