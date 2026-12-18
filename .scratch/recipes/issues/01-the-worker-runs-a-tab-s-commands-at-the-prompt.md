# 01: The worker runs a Tab's commands at the prompt

**Spec:** `.scratch/recipes/spec.md`

**What to build:** A Session can be created with a starting directory, a list of commands, and the Recipe and Tab names that created it. The worker types the commands into the new shell one at a time, each only when shell integration says the prompt is ready, and stops with an Alert event if one fails. The commands finish even if no Client is attached (ADR 0017). This works headless, through the debug attach command and test programs, so it can land with the server core.

**Blocked by:** neno-mvp 06 (Session list, names, Terminate and Ended), neno-mvp 10 (Zsh shell integration)

**Status:** resolved

- [x] Creating a Session can carry a starting directory, a list of commands, and the Recipe and Tab names. The protocol carries them from the first `neno-server` Release.
- [x] The new login shell starts directly in the starting directory. A missing directory falls back to the home directory, and the worker writes a warning onto the Session's screen, as with the recovery banner.
- [x] The Recipe and Tab names are stored in the Session's metadata. The commands are not stored once they've run.
- [x] The runner waits for the first prompt report, types a command followed by Enter, waits for the next prompt report and reads its exit status, then continues with the next command.
- [x] A non-zero exit stops the remaining commands and raises an Alert event naming the command and its exit status, remembered while nothing is attached. If Alerts aren't built yet, this ticket adds that event.
- [x] For shells other than bash and zsh, or when no prompt report arrives within 30 seconds, nothing is typed and the worker writes a banner listing the commands onto the Session's screen.
- [x] The runner works the same with no Client attached, and stops if the Session Ends.
- [x] Tested at the client-core seam with bash and zsh, a failing command, a long-running last command, an `sh` login shell, a broken prompt hook, a missing directory, and a run that completes while detached.

## Comments

- Protocol band 140–149: `CreateSession.directory/commands/recipe/tab` = 140–143, `RecipeLink`, `SessionSummary.recipe/alerts` = 140/141, body `Alert` = 140 (`SessionInfo.alerts` = 140). Details for later tickets: the shared note `recipes-worker.md`.
- Alerts weren't built yet, so this ticket adds the `Alert` event (title, body, and a `CommandFailed` with the command and exit status) and remembers Alerts in the worker while nothing is attached (in memory only, up to 16; lost if the worker dies). Listings show them, and the next attach gets them after its catch-up and clears them. Bell and OSC 9/777 Alerts are left to MVP 36.
- Decision to review: when the starting directory is missing, the shell starts at home with the warning **and the commands are not typed**; the banner lists them instead. They were meant for that directory, and the spec says commands must never land in the wrong place.
- Readiness is a prompt report, then `ICANON` off on the PTY for 30 ms (polled every 10 ms). A command is typed in a bracketed paste when the line editor turned mode 2004 on (bash ≥ 5.1, zsh ≥ 5.1), so key bindings can't change it; older shells get plain keys.
- A non-zero exit of the last, long-running command (a dev server stopped with Ctrl+C, say) still raises an Alert. Per MVP 36, the GUI must not show it for the Tab being looked at.
- "Broken prompt hook" is tested as a `~/.bash_profile` that `exec`s another bash, losing neno's hook. Tests shorten the 30 s timeout with `NENO_TEST_PROMPT_TIMEOUT_MS`.
- Tested at the client-core seam in a local sandbox (`crates/neno-server/tests/recipe_commands.rs`: bash 5.1 and zsh 5.8 here) and on all six container Hosts over SSH (`crates/neno-client-core/tests/recipe_commands.rs`: bash 4.2–5.2 and zsh 5.0–5.9, a run with no Client connected and a remembered Alert). fish wasn't tested (it isn't installed anywhere here); `sh` (bash as sh) stands in for shells without an integration.
- Resolved: merged into integration/all-specs in f0edfb0 (branch ticket/R01); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
- Validation (be133f2, 8206677): `recipe_commands::the_run_stops_when_the_session_ends`, `a_command_that_exits_the_shell_ends_the_run_with_the_session`.
