# Recipes

Status: ready-for-agent

Part of the neno MVP. The worker side ships in the first `neno-server` Release; the GUI side ships in milestone 3, after the command palette. It uses the vocabulary in GLOSSARY.md and follows ADRs 0003, 0009, 0011, 0013, 0016 and 0017. The palette is specified in the `command-palette` spec, and Alerts in the `neno-mvp` spec.

## Problem Statement

Most mornings I set up the same work by hand. On the same Hosts I open the same Tabs, and in each one I `cd` into a project, activate an environment, and start a dev server, a log tail or a coding agent.

- **It's tedious and error-prone.** I forget a Tab, start things in the wrong directory, or type the wrong command.
- **Reboots make me do it again.** When a Host reboots, neno Recovers my Sessions with fresh shells, which is right. But I then have to restart every dev server and log tail by hand.
- **The usual tools assume tmux.** Tools like tmuxinator and tmuxp do this through tmux, which neno replaces.
- **I want an agent to set it up.** I'd like to ask my coding agent to write the setup for me, the same way it can already edit my Hosts.
- **Running commands for me has to be safe.** neno would be typing commands into shells on my Hosts. They must never land in the wrong place, never run twice by accident, and never change without me knowing.

## Solution

A **Recipe** is a named set of Tabs that neno opens in one step. Each Tab has a Session name, a Host, a starting directory and a list of commands.

- **Opening one.** I open a Recipe from the command palette, with a key, or with `neno --recipe <name>`. neno opens or focuses each Host's window and creates the Tabs.
- **How commands run.** In each new Session, the worker on the Host types the commands one at a time, each only when the shell's prompt is ready, and stops with an Alert if one fails. The commands finish even if my laptop sleeps.
- **Opening it again is safe.** It picks up the Sessions the Recipe already created instead of duplicating them, and commands run only in Sessions it creates.
- **After a reboot.** Recovered Sessions never rerun commands on their own. A "Run Recipe commands again" command restarts them on purpose.
- **Approval.** Before running a Recipe's commands the first time, or after they change, neno shows them and asks.
- **Agents.** Recipes live in the config file. The configuration skill teaches coding agents to write them.

## User Stories

### Defining Recipes

1. As a neno user, I want to define a Recipe in my config file as a named set of Tabs, so that my usual setup is written down once.
2. As a user, I want each Tab in a Recipe to have a Session name, so that I can recognise its Tab and its Session later.
3. As a user, I want each Tab to name its Host, with a default Host for the whole Recipe, so that one Recipe can set up work across several Hosts.
4. As a user, I want each Tab to have a starting directory where its shell starts, so that I don't need a `cd` as the first command.
5. As a user, I want each Tab to have a list of commands, so that it starts my dev server, log tail or agent for me.
6. As a user, I want to mark one Tab to be focused after the Recipe opens, so that I land where I want to type.
7. As a user, I want a Recipe's Tabs to open in the order I listed them, after any Tabs already open, so that the result is predictable.
8. As a user, I want `neno config check` to report Recipes that name unknown Hosts, duplicate Recipe names and duplicate Tab names, with line numbers, so that mistakes are caught before I open a Recipe.
9. As a user, I want Recipe changes to apply when I save the config file, so that I can refine a Recipe without restarting neno.
10. As a coding agent, I want `neno config schema` to describe Recipes, so that I can write them without guessing.
11. As a user who prefers agents, I want the configuration skill to document Recipes with checked examples, so that I can ask for "a recipe that opens my api repo with a dev server and a log tail" and get a correct one.

### Opening a Recipe

12. As a user, I want an "Open recipe…" command in the palette listing all my Recipes, so that I can pick one.
13. As a user, I want every Recipe to appear directly in the palette's search, so that typing its name is enough to open it.
14. As a user, I want to bind a key to a Recipe in `[keys]`, so that my daily setup is one keystroke.
15. As a user, I want `neno --recipe <name>` to open a Recipe in the running neno, or start neno if it isn't running, so that I can open it from a terminal or a launcher.
16. As a user, I want opening a Recipe to open or focus the window of each Host it uses, so that one window per Host still holds.
17. As a user, I want one unreachable Host not to hold up the rest of a Recipe, so that I can start working while it reconnects, with its Tabs opening once it does.
18. As a user, I want no Recipe to open by itself when neno starts, so that neno opens exactly as I left it.

### How commands run

19. As a user, I want each command typed only when the shell's prompt is ready, so that commands never land in my rc files or a password prompt.
20. As a user, I want commands to run one at a time, each after the previous one returns to the prompt, so that they behave like a sequence I'd type myself.
21. As a user, I want a long-running last command, like a dev server, to keep running, so that a Recipe can leave things running for me.
22. As a user, I want a failing command to stop the rest of that Tab's commands and raise an Alert, so that I notice and nothing runs on a broken state.
23. As a user, I want a Recipe's commands to finish even if my laptop sleeps or the network drops, so that a slow setup completes without me.
24. As a user, I want Recipe commands in my shell history like anything I type, so that I can rerun them by hand and Recovery brings them back.
25. As a fish or sh user, I want my Recipe's commands shown in a banner instead of typed, so that nothing is typed blindly into a shell neno can't read.
26. As a user whose starting directory is missing, I want the shell to start in my home directory with a warning, so that the Tab still opens.

### Opening it again

27. As a user, I want opening a Recipe again to focus its open Tabs, attach its detached Sessions, Recover its Interrupted ones and create only the missing ones, so that running my quick init twice never duplicates anything.
28. As a user, I want commands to run only in Sessions the Recipe creates, so that reopening never restarts something that's already running.
29. As a user who renamed a Recipe's Session, I want the Recipe to still recognise it, so that renaming doesn't break reuse.
30. As a user with the same Recipe on two computers, I want opening it on the laptop to reuse the Sessions the desktop created, so that both computers continue the same work.
31. As a user opening the same Recipe from two computers at the same moment, I want only one Session per Tab created, so that a race never doubles my dev servers.

### After a reboot

32. As a user whose Host rebooted, I want Recovered Sessions never to rerun Recipe commands on their own, so that nothing unexpected executes.
33. As a user, I want a "Run Recipe commands again" command in Tabs a Recipe created, so that I can restart my dev servers after a reboot in one step.
34. As a user, I want that command absent from other Tabs, and from Tabs whose Recipe I deleted, so that it only appears when it means something.

### Approval

35. As a user, I want neno to show a Recipe's commands and ask before running them for the first time, so that I know what will run on my Hosts.
36. As a user whose config file was edited by a coding agent, I want neno to ask again whenever a Recipe's commands, Hosts or starting directories changed, so that a silent edit can't run something new or somewhere new.
37. As a user, I want the approval dialog to offer "Run", "Open without running" and "Cancel", so that I can still get my Tabs without the commands.
38. As a user, I want an unchanged Recipe never to ask again on this computer, so that the quick init stays quick.
39. As a user, I want "Run Recipe commands again" to follow the same approval rule, so that rerunning changed commands is checked too.

## Implementation Decisions

### Defining Recipes (ADR 0017)

- **Where they live.** Recipes are tables in the config file, next to Hosts. Each Recipe has:
  - a name
  - an optional default Host
  - an ordered list of Tabs
- **Each Tab** has:
  - a Session name
  - an optional Host, falling back to the Recipe's default
  - an optional starting directory
  - an ordered list of commands
  - an optional focus flag
- **No environment settings.** A Tab has no environment variables (ADR 0011). Commands can `export` what they need.
- **Names.** Recipe names and Tab names use letters, digits, `-` and `_`, so a Recipe name can be part of a command ID.
- **Validation.** `neno config check` reports, with line numbers:
  - a Tab with no Host and no Recipe default
  - a Host that isn't configured and isn't an ssh_config alias
  - duplicate Recipe names
  - duplicate Tab names within a Recipe
  - more than one focused Tab
  - invalid names
- **Schema and reload.** `neno config schema` describes Recipes. Recipes reload when the config file is saved, like everything else in it.

### Commands and entry points (ADR 0016)

- **One command per Recipe.** Every Recipe becomes a command with the ID `recipe.open.<name>`, regenerated on reload. Typing the Recipe's name in the command palette finds it, and `[keys]` can bind it.
- **Open recipe….** A command that lists every Recipe in a value step.
- **Run Recipe commands again.** It applies only in a Tab whose Session records a Recipe and Tab that still exist in the config file. It needs the Host to be connected, and it needs Control, because it types into the Session.
- **From a terminal.** `neno --recipe <name>` reaches the running instance the way `--connect` does, and starts neno if nothing is running. An unknown name is an error that lists the Recipe names.
- **Never at launch.** No Recipe opens on its own when neno starts. Workspace restore reopens what was open.

### Opening a Recipe (client core)

- **Approval first** (see Approval below). Cancelling stops here, and "Open without running" continues with no commands.
- **Per Host.** neno groups the Tabs by Host, then opens or focuses each Host's window (ADR 0003). A Host that isn't reachable yet shows its connection state in its window. Its part of the Recipe waits until the Host connects, and is dropped if that window is closed first. The other Hosts carry on.
- **Per Tab,** on its Host:
  - If a Session's metadata records this Recipe and Tab name, neno reuses it. It focuses that Session's Tab if one is open in the window. Otherwise it attaches the Session in a new Tab, which Recovers it if it's Interrupted.
  - If no Session matches, neno creates one with the Tab's Session name, starting directory, commands, and Recipe and Tab names.
  - Matching uses the recorded Recipe and Tab names, never the Session name, so renaming a Session doesn't break reuse. Two computers with the same Recipe in their config files reuse each other's Sessions.
- **No duplicates.** Creating a Recipe Session takes a lock on the Host for that Recipe and Tab, and checks again for a match while holding it. Two Clients opening the same Recipe at once therefore create one Session per Tab. If an earlier race left more than one match, the most recently attached Session is used and the rest are left alone.
- **Tab order and focus.** New Tabs are added in the Recipe's order, after Tabs already open in each window. At the end, neno focuses the Tab marked for focus, or the Recipe's first Tab.

### Running commands (worker, first `neno-server` Release)

- **Session creation.** Creating a Session can carry a starting directory, a list of commands, and the Recipe and Tab names (ADR 0009: present from the first Release). The Recipe and Tab names go into the Session's metadata. The commands don't: they're held only until they've run.
- **Starting directory.** The new login shell starts directly in it. If the directory is missing, the shell starts in the home directory and the Tab shows a warning, as in Recovery.
- **The command runner.** The worker:
  1. waits for shell integration's first prompt report
  2. types the first command followed by Enter
  3. waits for the next prompt report and reads its exit status
  4. carries on with the next command if the status is zero
  5. otherwise stops and raises an Alert naming the command and its exit status

  The runner works the same whether or not a Client is attached. It stops if the Session Ends.
- **Shells without integration.** For shells other than bash and zsh, nothing is typed, and the commands are delivered to the Tab as a banner that lists them. If a bash or zsh shell sends no prompt report within 30 seconds of starting, the runner gives up and delivers the same banner.
- **Running again.** A run-commands request for an existing Session (from "Run Recipe commands again") must come from the Client in Control. It is refused while a run is still in progress, and otherwise follows the same runner rules.
- **Recovery.** Recovery never starts the runner. The Recipe and Tab link survives in the metadata, so reuse and running again keep working after a reboot.
- **Typing alongside.** Commands are ordinary input to the shell, so they land in history and Recovery restores them. If someone types into the Session while a run is in progress, both inputs reach the shell, and the runner still only ever types at a fresh prompt.

### Approval

- **The dialog.** Before commands run, neno shows a dialog listing each Tab's Host, starting directory and commands, with three choices: "Run", "Open without running" and "Cancel".
- **What's remembered.** An approval is stored in the Workspace state file. It's keyed by the Recipe name and a hash of every Tab's Host, starting directory and commands, so any change to what would run, or where, asks again.
- **When it asks.** It asks before running a Recipe's commands, and before "Run Recipe commands again", unless that exact content was approved on this computer before. Reopening a Recipe that creates no new Sessions runs nothing, so it never asks.

### Configuration skill (ADR 0013)

- **What it covers.** The configuration skill documents Recipes: the fields, how commands run (at the prompt, one at a time, stopping on failure), reuse when a Recipe is opened again, approval, and the absence of reruns after a reboot.
- **Guidance for agents.** The skill tells agents to prefer a starting directory over a `cd` command, and to put a long-running command last.
- **CI.** CI runs every Recipe example in the skill through `neno config check`.

## Testing Decisions

- **What a good test is.** As in the MVP spec: test behaviour through a public seam and assert what the user, or a program in a Session, would observe, never internal structure.
- **Seam 1: the client core against real `neno-server` in containers.** Recipes are opened through the client core API against container Hosts, and a test program in each Session records what it receives. Scenarios:
  - the shell starts in the starting directory, or in the home directory with a warning when the directory is missing
  - commands are typed only after the prompt, in order, each after the previous one returns
  - a failing command stops the rest and raises an Alert
  - commands finish while the Client is disconnected
  - with `sh` as the login shell, nothing is typed and the banner lists the commands
  - a bash shell whose rc file breaks the prompt hook gets the banner after the timeout
  - reopening reuses Sessions, creates only missing ones, and runs nothing in reused Sessions
  - a renamed Session is still reused
  - two Clients opening the same Recipe at once create one Session per Tab
  - after a simulated reboot, Recovery runs nothing, and running again types the commands
  - running again is refused without Control and while a run is in progress
- **Seam 2: the Client above the platform layer.** Driven by synthetic key and text events and `neno --recipe`, and checked through rendered frames and the Workspace state file. Scenarios:
  - `recipe.open.<name>` and "Open recipe…" appear in the palette, and a `[keys]` binding opens the Recipe
  - the approval dialog lists Hosts, directories and commands, with golden images
  - "Run", "Open without running" and "Cancel" each behave as described
  - an approval is remembered, and is asked again after a command, Host or directory changes
  - multi-Host Recipes open or focus each window, with Tab order and focus as specified
  - an unreachable Host opens its Tabs once it connects
  - "Run Recipe commands again" appears only in Recipe Tabs whose Recipe still exists
  - `neno --recipe` reaches the running instance, and an unknown name lists the Recipes
- **Seam 3: the `neno config check` CLI.** Each validation rule above, with line numbers, and `neno config schema` describing Recipes.
- **CI:** the configuration skill's Recipe examples pass `neno config check`.
- **Prior art.** neno has no tests yet. These scenarios join the MVP spec's Seam 1 and Seam 2 harnesses. tmuxinator and tmuxp are external references for what users expect from a Recipe file.

## Out of Scope

- Opening Recipes automatically at launch, on a schedule, or on any other trigger.
- Rerunning Recipe commands automatically after a reboot or a worker crash.
- Environment variables per Tab (ADR 0011). Commands can `export` what they need.
- Split panes or other layouts beyond Tabs (ADR 0003).
- Recipes stored on Hosts or inside project repositories. Recipes live in the Client's config file only.
- Conditions, retries, waiting for ports or URLs, variables or templates in Recipes.
- Saving the current Workspace as a Recipe.
- Running Recipe commands in Sessions the Recipe didn't create.
- Typing commands into fish or other shells without neno's shell integration.

## Further Notes

- **Milestones.** The worker side (starting directory and commands at creation, the runner, the Recipe link in metadata, and running again) goes into the first `neno-server` Release, so no older server lacks it. The GUI side lands in milestone 3, after the command palette. The worker raises the failure Alert from the start, and it shows in the GUI once Alerts land in milestone 4 (MVP ticket 36).
- **ADR 0017** records why the worker types the commands at the prompt, why they run once, and why they need approval.
- **Details proposed at the end of the grilling, not explicitly confirmed:**
  - the three-way approval dialog
  - the home-directory fallback for a missing starting directory
  - an unreachable Host not blocking the rest of the Recipe
  - "Run again" disappearing when its Recipe is deleted
  - the `neno config check` rules
- **Decided while writing this spec:**
  - the character set for Recipe and Tab names
  - the creation lock against duplicate Sessions
  - the 30-second timeout for a missing prompt report
  - focusing the first Tab when none is marked
  - an unreachable Host's part of the Recipe waiting until the window closes
  - the approval hash covering Hosts and starting directories as well as commands
  - running again needing Control, and being refused during a run
