---
name: neno-config
description: Edit the config file of neno, the terminal whose shells live on remote Hosts, to add, change or remove Hosts, Recipes and settings. Use when the user asks to change neno's configuration (such as "add host dev"), asks for another terminal font or font size, asks for a Recipe that opens a set of Tabs and runs commands in them, or when neno reports a problem in its config file.
---

# Editing neno's configuration

neno keeps its Hosts, Recipes and settings in one hand-editable TOML file, the config file, and reloads it whenever it is saved. neno has no settings screen: editing this file is how its configuration changes.

The file belongs to the neno Client, the desktop app, so this skill is for an agent on the user's desktop computer. An agent inside a remote Session (a shell that neno shows from a Host) can't change the Client's configuration: the file and the `neno` command are on the desktop, not on the Host.

## Steps

1. **Check that you're on the desktop.** If the `NENO_SESSION_ID` environment variable is set, you're inside a neno Session on a Host: stop, and tell the user to ask an agent on their desktop, or to edit the file there themselves. If there's no `neno` command, neno isn't installed on this computer: tell the user that.
2. **Find the file.** `neno config path` prints where it is. It may not exist yet; then create it, and its folder.
3. **Look up the keys.** `neno config schema` prints the file's JSON Schema, whose descriptions say what each key means and what it defaults to. Write only keys the schema has: neno rejects an unknown key, and a file with an error isn't applied at all (the window keeps the last good configuration and shows the error).
4. **Edit the file in place.** Change what the user asked for, and keep everything else as it was: their comments, order and formatting.
5. **Check the file.** Run `neno config check`. It prints each problem as `FILE:LINE:COLUMN: error: message` (or `warning:`). Fix each one and check again, until it prints `<path>: no problems found`.
6. **Tell the user what changed.** neno applies the saved file by itself, so there is nothing to restart.

## Hosts

A Host is a remote computer neno connects to, saved as `[hosts.<name>]`. The name is what the window title and the host picker show. Every key in an entry is optional; the schema describes them.

Every alias in `~/.ssh/config` is a Host already, and neno reads `~/.ssh/config` afresh on every connect. When the user names a `Host` alias from there (look in `~/.ssh/config` and the files it `Include`s), an empty entry adds it to the file, and its connection settings stay in `~/.ssh/config`:

```toml config.toml
[hosts.dev]
```

Any other Host needs its address, unless its name is the address, and only the settings that differ from the defaults:

```toml config.toml
[hosts.web]
address = "web.example.com"
user = "deploy"
port = 2222
identity-file = "~/.ssh/deploy_ed25519"
```

A name that isn't a bare TOML key needs quotes, and an address:

```toml config.toml
[hosts."build box"]
address = "10.0.0.7"
```

- A Host's own settings win over `~/.ssh/config`.
- `identity-file` is a private key that neno tries first, like `ssh -i`. `~` and relative paths start in the home directory.
- There is no key for passwords: neno asks for one when it connects, and keeps it only in memory.
- Programs on a Host can put text on the local clipboard (OSC 52, as when vim yanks). To lock down a Host the user doesn't trust, turn that off; programs can never read the clipboard either way:

```toml config.toml
[hosts.shared]
address = "shared.example.com"
clipboard-write = false
```
- To remove a Host, delete its whole table.

## Recipes

A Recipe is a named set of Tabs that neno opens in one step, typing commands into each new Session. Before writing or changing one, read [recipes.md](recipes.md): it says how the commands run and how to write them.

## Font

The terminal font is the `[font]` table: `family` and `size`. Without it, neno draws with JetBrainsMono Nerd Font Mono, which is built into neno, at 12 points.

```toml config.toml
[font]
size = 13.5
```

- `size` is in points, from 4 to 144, whole or decimal. neno scales it for HiDPI displays by itself, so don't raise it for a HiDPI screen.
- For `family`, run `neno config fonts`: it lists the font families neno finds on this computer, including the user's own fonts in `~/.local/share/fonts`. Copy a name from that list (case doesn't matter), and prefer a monospaced family.
- Fancy prompts (Starship, Powerlevel10k, Oh My Posh) need Nerd Font icons: the built-in font has them, and so does any family whose name contains "Nerd Font". Characters a family lacks come from other installed fonts.
- `neno config check` warns about a family that isn't installed; neno then uses its built-in font at the configured size. To go back to the built-in font, delete `family`.
