# 05: Copy actions in Changes

**What to build:** Right-clicking a changed file offers "Copy path" and "Copy relative path"; a selection copies with a reference naming the file, the lines and the comparison, the text kept in a `diff` block with its markers: the left column cites the base's lines, the right column the comparison's, and unified view the comparison's plus `, was …` for removed lines.

**Blocked by:** 03 (Reading diffs), files-panel 04 (Copy actions in Files)

**Status:** ready-for-agent

- [ ] Headless tests check each form against the window's clipboard.
- [ ] A walkthrough step reviews a change in Changes.
