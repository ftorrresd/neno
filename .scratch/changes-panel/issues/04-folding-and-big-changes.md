# 04: Folding and big changes

**What to build:** Each file's diff folds, with "Collapse all" and "Expand all". A file over 1,000 changed lines starts folded and loads its hunks when expanded; binary files show their sizes; renames and mode changes are shown. A "Whole repository" switch widens the scope. Folds and the scroll position survive a refresh.

**Blocked by:** 01 (Tracer: HEAD to working tree)

**Status:** ready-for-agent

- [ ] Bridge tests: a large file arrives without hunks until asked; renames and modes are reported; scope under the working directory and whole repository.
- [ ] Headless tests: folds and scroll kept across a refresh; choices remembered between runs.
