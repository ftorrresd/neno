# 02: git marks in the tree

**What to build:** Untracked and modified files are marked `U` and `M` in the Theme's colours and gitignored files are dimmed, using the Host's `git` without taking locks. A Host without `git` shows the tree without marks.

**Blocked by:** 01 (Tracer: the menu button and Files)

**Status:** ready-for-agent

- [ ] The listing carries git's status when the directory is in a repository; `git` runs with `GIT_OPTIONAL_LOCKS=0`, no pager and no prompts.
- [ ] Bridge tests: status on a sandbox repository; no marks with `git` off PATH; no `index.lock` created and the index unchanged.
- [ ] The container Host images gain `git`.
