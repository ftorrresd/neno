# 33: Drops by drag and drop

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Dragging a local file onto a Tab copies it to that Host and types its remote path into the Session, so a coding agent running there can read it. The path only goes into the shell it was meant for, and never with Enter.

**Blocked by:** 25 (Title bar and Tabs), 32 (Transfer channel)

**Status:** ready-for-agent

- [ ] Dropping files onto a Tab copies each one into that Session's private Drops folder in the Host's per-machine cache.
- [ ] Each Drop records the Host, Session and generation at drop time. The path is typed only if that Session is still attached, its generation is unchanged and this Client holds Control. Otherwise neno shows the finished path instead.
- [ ] The path is quoted only when needed, inserted as a bracketed paste when the program supports it, and followed by a space, never Enter. Control characters can't get in.
- [ ] Switching Tabs while a Drop is copying doesn't change where its path goes.
- [ ] Several files are copied separately, each succeeding or failing on its own.
- [ ] neno asks before Dropping a directory or a very large file.
- [ ] Drops are deleted when their Session Ends, and Drops older than seven days are deleted when a Client connects.
