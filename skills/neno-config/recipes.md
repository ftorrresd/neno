# Recipes

A Recipe is a named set of Tabs that neno opens in one step. Each Tab is a Session on a Host: neno creates it in a starting directory and types the Tab's commands into its shell. The user opens a Recipe from neno's command palette, by its name.

Write Recipes in the config file with the Steps in SKILL.md: look the keys up with `neno config schema`, and finish with `neno config check`.

## Writing one

A Recipe is a `[recipes.<name>]` table, and each Tab is a `[[recipes.<name>.tabs]]` table below it, in the order the Tabs open. For "a recipe that opens my api repo on dev with a dev server and a log tail":

```toml config.toml
[hosts.dev]

[recipes.api]
host = "dev"

[[recipes.api.tabs]]
name = "server"
directory = "~/src/api"
commands = ["source .venv/bin/activate", "make run"]
focus = true

[[recipes.api.tabs]]
name = "logs"
directory = "~/src/api"
commands = ["tail -F logs/api.log"]

[[recipes.api.tabs]]
name = "shell"
directory = "~/src/api"
```

- **Names.** Recipe and Tab names use ASCII letters, digits, `-` and `_`. A Tab's name is also the name of the Session it creates, and each Tab of a Recipe has its own.
- **Hosts.** The Recipe's `host` is the Host of every Tab that names none; a Tab's own `host` wins. Each one names a Host in `[hosts]`, an alias in `~/.ssh/config`, or `local`, the Local Host (this computer). When the user names a Host that is neither, add it under `[hosts]` first, as in SKILL.md's Hosts section.
- **Starting directory.** Put the project folder in `directory`: the shell starts there, so the commands need no `cd`. `~` is the home directory on the Host.
- **Commands.** Write one command per string, in the order the user would type them. They run in the same shell, so what a command sets up (`source`, `export`, `cd`) holds for the ones after it. Use `export` for environment variables: a Tab has no environment settings.
- **The long-running command goes last.** neno types each command only after the previous one has finished, so a dev server, log tail or coding agent ends its Tab's list. A Tab with two long-running commands is two Tabs.
- **Focus.** `focus = true` marks the Tab the user lands in. Mark at most one; without one, the first Tab is focused.

A Recipe can span Hosts: neno opens or focuses each Host's window and adds that Host's Tabs to it.

A Tab on this computer next to Tabs on a Host:

```toml config.toml
[hosts.dev]

[recipes.review]
host = "dev"

[[recipes.review.tabs]]
name = "server"
directory = "~/src/api"
commands = ["make run"]

[[recipes.review.tabs]]
name = "notes"
host = "local"
directory = "~/notes"
focus = true
```

```toml config.toml
[hosts.dev]

[hosts.prod]
address = "prod.example.com"
user = "deploy"

[recipes.release]
host = "dev"

[[recipes.release.tabs]]
name = "build"
directory = "~/src/shop"
commands = ["git pull --ff-only", "make release"]

[[recipes.release.tabs]]
name = "prod-logs"
host = "prod"
commands = ["journalctl -fu shop"]
focus = true
```

## How the commands run

The worker on the Host types the commands, so they finish even if the user's computer sleeps or the network drops:

1. It waits until the shell's prompt is ready, then types the first command and presses Enter.
2. When the prompt returns, it reads the command's exit status. Zero: it types the next command. Anything else: it stops, and the Tab shows an Alert naming the command and its status.

Commands land in the shell's history like typed ones. They run this way in bash and zsh; in other shells (fish, sh) neno shows the commands in a banner for the user to type.

## Opening a Recipe again

Opening a Recipe again finds the Sessions it created, by the Recipe's and the Tab's names, and creates only the missing ones. Commands run only in Sessions the Recipe creates, so a changed command takes effect in new Sessions, or in an open one through "Run Recipe commands again" (below). Renaming a Recipe or Tab in the file makes it a new one, with new Sessions next time it opens; renaming a Session in neno keeps its link.

## Approval

Before neno runs a Recipe's commands the first time, it shows each Tab's Host, starting directory and commands, and asks the user to approve them. Any change to a command, Host or starting directory asks again, and so does a change to where a Host connects (its `[hosts.<name>]` address, user, port or identity file, or the ssh_config entry behind it). After writing or changing a Recipe, tell the user that neno will show its commands for approval when they next open it.

## After a reboot

When a Host reboots, neno Recovers its Sessions with fresh shells and runs no Recipe commands in them. The user restarts them on purpose with the "Run Recipe commands again" command in the Tab, which asks for approval in the same way.
