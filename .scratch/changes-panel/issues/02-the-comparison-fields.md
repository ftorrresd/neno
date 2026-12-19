# 02: The comparison fields

**What to build:** Two fields, base and compare, offer the working tree, staged changes, `HEAD`, local and remote branches, tags, or a typed commit checked as it is typed, with a swap button. Two commits compare from their merge base by default, with a switch for a direct comparison. The fields reset to `HEAD` → working tree in another repository.

**Blocked by:** 01 (Tracer: HEAD to working tree)

**Status:** ready-for-agent

- [ ] Bridge tests: staged changes; branch against branch, from the merge base and directly; a remote-tracking branch; a tag; valid and invalid typed commits.
- [ ] A headless test: the fields survive a `cd` within the repository and reset in another one.
- [ ] Golden images of the fields with suggestions.
