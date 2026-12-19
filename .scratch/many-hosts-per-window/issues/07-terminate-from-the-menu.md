# 07: Terminate from the menu

**What to build:** A Session in the Host's menu can be Terminated with Delete or its ×: at once when it is detached, after a confirmation naming it when it is attached. "Terminate detached Sessions…" in the menu and the palette ends every detached Session of the Host, with a notice saying how many. "Terminate session" on the current Tab always confirms.

**Blocked by:** 06 (The Host's menu)

**Status:** ready-for-agent

- [ ] `sessions.terminate_detached` exists, with a Host value step in the palette.
- [ ] Tests: a detached Session ends without a question; one shown by another Client asks first; the bulk command's notice gives the count.
- [ ] `session.terminate` asks even when the shell waits at its prompt.
