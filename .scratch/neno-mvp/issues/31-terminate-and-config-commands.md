# 31: Terminate and config commands

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Ending a Session on purpose is a deliberate command, and the config file is easy to find from inside neno.

**Blocked by:** 25 (Title bar and Tabs), command-palette 02 (The command palette)

**Status:** resolved

- [x] A 'Terminate session' command ends the current Tab's Session.
- [x] It asks for confirmation when a program other than the shell is running, judged from shell integration's prompt reports.
- [x] A 'Show config file location' command shows the config file's path.
- [x] Both are commands in the command registry, with no default key.

## Comments

- "Program running" = the worker's view when asked: the shell reported a prompt (shell integration) and none of its jobs or subshells is the terminal's foreground group (new `PromptState.at_prompt`/`SessionSummary.at_prompt`, field 150). Background jobs (`cmd &`) don't count. A shell without an integration, or an older `neno-server`, can't tell, so Terminate always asks there.
- Show config file location is a dialog with the path (and whether the file exists yet) and a "Copy path" button; it doesn't open a file manager.
- Verified at Seam 2 (`crates/neno/tests/terminate.rs`, local bridges, bash); not run on a display or against container Hosts/zsh (the at-prompt rule is shell-agnostic, tested on bash in `neno-server/tests/shell_integration.rs`).
- Resolved: merged into integration/all-specs in eecae3c (branch ticket/M31); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
