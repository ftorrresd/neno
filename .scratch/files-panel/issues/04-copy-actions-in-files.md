# 04: Copy actions in Files

**What to build:** Right-clicking a file or folder offers "Copy path" (absolute on the Host) and "Copy relative path" (to the working directory). In the viewer, a mouse selection can be copied, or copied with a reference: the path and lines, then the text in a fenced block tagged with its language.

**Blocked by:** 03 (The viewer with highlighting)

**Status:** ready-for-agent

- [ ] A one-line selection is cited as `path:12`; a partial-line selection cites whole lines and copies exactly what is selected; paths outside the working directory use `../`.
- [ ] Headless tests check each copy against the window's own clipboard.
