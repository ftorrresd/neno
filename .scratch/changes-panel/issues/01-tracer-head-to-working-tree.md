# 01: Tracer: HEAD to working tree

**What to build:** Changes (Ctrl+Shift+G, or the menu) shows in the Panel what changed between `HEAD` and the working tree under the visible Tab's working directory: a tree of changed files grouped by directory, with +/− counts, beside each file's unified diff, untracked files included and gitignored ones left out. It refreshes at each prompt and with a button, and says "not a git repository" or that `git` isn't installed on the Host.

**Blocked by:** files-panel 02 (git marks in the tree)

**Status:** ready-for-agent

- [ ] New bridge requests give the repository's refs and a comparison (per-file paths, status, counts, modes and hunks), streamed within the frame limit; `git` runs read-only with `--no-ext-diff`, no locks, no pager, no prompts, no colour.
- [ ] Clicking a file scrolls to its diff.
- [ ] Bridge tests on sandbox repositories, including an untracked dotfile and an ignored file; no `index.lock`, index and refs unchanged.
- [ ] A container test (`…_on_almalinux_9`) shows Changes from a real Host's `git`.
