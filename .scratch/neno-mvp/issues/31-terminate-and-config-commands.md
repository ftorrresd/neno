# 31: Terminate and config commands

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Ending a Session on purpose is a deliberate command, and the config file is easy to find from inside neno.

**Blocked by:** 25 (Title bar and Tabs), command-palette 02 (The command palette)

**Status:** ready-for-agent

- [ ] A 'Terminate session' command ends the current Tab's Session.
- [ ] It asks for confirmation when a program other than the shell is running, judged from shell integration's prompt reports.
- [ ] A 'Show config file location' command shows the config file's path.
- [ ] Both are commands in the command registry, with no default key.
