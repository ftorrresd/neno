---
name: neno-config
description: Edit the config file of neno, the terminal whose shells live on remote Hosts, to add, change or remove Hosts, Recipes, key bindings and settings. Use when the user asks to change neno's configuration (such as "add host dev"), asks for another colour theme or terminal font or font size, asks for a Host's window to look different (such as "make prod red"), asks to add or write a colour theme of their own (a Ghostty theme file or colours they describe), asks for a Recipe that opens a set of Tabs and runs commands in them, asks to change which keys run neno's commands (such as "open the palette with Ctrl+P"), or when neno reports a problem in its config file.
---

# Editing neno's configuration

neno keeps its Hosts, Recipes, key bindings and settings in one hand-editable TOML file, the config file, and reloads it whenever it is saved. neno has no settings screen: editing this file is how its configuration changes.

The file belongs to the neno Client, the desktop app, so this skill is for an agent on the user's desktop computer. An agent inside a remote Session (a shell that neno shows from a Host) can't change the Client's configuration: the file and the `neno` command are on the desktop, not on the Host.

## Steps

1. **Check that you're on the desktop.** If the `NENO_SESSION_ID` environment variable is set, you're inside a neno Session on a Host: stop, and tell the user to ask an agent on their desktop, or to edit the file there themselves. If there's no `neno` command, neno isn't installed on this computer: tell the user that.
2. **Find the file.** `neno config path` prints where it is. It may not exist yet; then create it, and its folder.
3. **Look up the keys.** `neno config schema` prints the file's JSON Schema, whose descriptions say what each key means and what it defaults to. Write only keys the schema has: neno rejects an unknown key, and a file with an error isn't applied at all (the window keeps the last good configuration and shows the error). A `theme` naming no Theme, or a key for a Recipe the file doesn't have, is only a warning: the rest applies, with the default Theme or without that key, and `neno config check` still prints it.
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
- Host keys: neno checks them against the OpenSSH known_hosts files (`~/.ssh/known_hosts`, or the files `UserKnownHostsFile` and `GlobalKnownHostsFile` name in `~/.ssh/config`) and its own `known_hosts` next to the config file. It never writes the OpenSSH files: a key the user accepts goes to neno's own file, and a changed key is replaced only when the user says so. To trust a Host's key, the user connects and accepts it; don't edit either file for them.
- Programs on a Host can put text on the local clipboard (OSC 52, as when vim yanks). To lock down a Host the user doesn't trust, turn that off; programs can never read the clipboard either way:

```toml config.toml
[hosts.shared]
address = "shared.example.com"
clipboard-write = false
```
- To remove a Host, delete its whole table.

### The Local Host

`local` is the Local Host: this computer, which neno reaches without SSH and opens when nothing else is open. It needs no entry. `[hosts.local]` may set only what makes sense without SSH, `theme` and `clipboard-write`, for example to tell local windows from remote ones at a glance:

```toml config.toml
[hosts.local]
theme = "Catppuccin Latte"
clipboard-write = false
```

- `address`, `user`, `port` and `identity-file` under `[hosts.local]` are errors. To reach this computer over SSH as well, give that Host another name (`[hosts.desk]` with `address = "localhost"`).
- `local` always means the Local Host, in the config file, Recipes and `neno --connect local`. A `Host local` alias in `~/.ssh/config` is never used: `neno config check` warns about it. If the user wants it, rename the alias there (or tell the user to), and use the new name in neno.
- Write `local` in lower case: Host names are case-sensitive, so `[hosts.Local]` or `host = "LOCAL"` names a Host reached over SSH, and `neno config check` warns about it.
- A Recipe opens Tabs on it with `host = "local"` (see [recipes.md](recipes.md)).

## Recipes

A Recipe is a named set of Tabs that neno opens in one step, typing commands into each new Session. Before writing or changing one, read [recipes.md](recipes.md): it says how the commands run and how to write them.

## Theme

The Theme colours the terminal and neno's own window. The top-level `theme` names it; without it, neno uses Tokyo Night.

```toml config.toml
theme = "Catppuccin Latte"
```

- `neno config schema` lists the Themes bundled with neno as the examples of `theme`. Copy a name from there: case doesn't matter, accents do (`"Rosé Pine"`). For a family the user names without a variant ("Gruvbox", "Catppuccin"), ask which variant, or pick the dark one for a dark request and the light one for a light request.
- For a Theme that isn't bundled (one the user found online, or colours they describe), or to adjust a bundled one, write a Theme file: read [themes.md](themes.md) first.
- The user can also pick a Theme in neno itself: the command palette's "Theme…" previews each one and writes this same `theme` setting, at the top level or in the Host's entry.
- `theme` and `bold-is-bright` are top-level keys: write them above the file's first `[table]` line, where TOML puts keys that belong to no table.
- `bold-is-bright = true` draws bold text in the first eight terminal colours in their bright versions, as many older terminals do. Without it, bold text keeps its colour.

```toml config.toml
theme = "Gruvbox Dark Medium"
bold-is-bright = true

[hosts.dev]
```

- The Theme never follows the desktop's light or dark mode; it changes only when the file does. Colours that programs or shell setups (base16-shell, pywal) set themselves stay on top of it.

### A Theme per Host

A Host's entry can have its own `theme`, so that its window, title bar and Tabs included, looks different from every other, as production should. Hosts without one use the top-level `theme`. Choose one that stands out from the user's default (a light Theme against a dark default, or the reverse) and put it in the Host's entry:

```toml config.toml
theme = "Tokyo Night"

[hosts.prod]
address = "prod.example.com"
theme = "Gruvbox Light Hard"
```

When the Host is only an alias in `~/.ssh/config`, add an entry holding just the Theme; its connection settings stay in `~/.ssh/config`, which neno never writes:

```toml config.toml
[hosts.prod]
theme = "Dracula"
```

- If the file already has `[hosts.prod]`, add `theme` to that table; a second `[hosts.prod]` is an error.
- To give the Host the default Theme again, delete its `theme` line (and the entry, if nothing else is left in it and the Host is in `~/.ssh/config`).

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

## Key bindings

Every neno action is a command with an ID, such as `palette.open` or `tab.new`. The `[keys]` table says which keys run which commands. `neno config schema` lists every command ID under `keys`, each with its title in the command palette and its default key. An entry replaces that command's default keys; the commands the table leaves out keep theirs.

For "open the palette with Ctrl+P":

```toml config.toml
[keys]
"palette.open" = "Ctrl+P"
```

A list gives a command several keys, and the palette shows the first. To add a key and keep the default, list both:

```toml config.toml
[keys]
"clipboard.paste" = ["Ctrl+Shift+V", "Shift+Insert"]
```

An empty list unbinds a command, and its key then reaches the program in the terminal:

```toml config.toml
[keys]
"tab.close" = []
```

A key runs one command. To give a command a key that another command has by default, give that other command new keys (or `[]`) in the same edit, as when swapping two keys:

```toml config.toml
[keys]
"host.choose" = "Ctrl+Shift+T"
"tab.new" = "Ctrl+Shift+N"
```

- Write each command ID in quotes, as above; neno writes the table that way too.
- A key is one combination: modifiers (`Ctrl`, `Alt`, `Shift`, `Super`) and one key, joined by `+`, such as `Ctrl+Shift+T`, `Ctrl+PageDown` or `Alt+F2`. A character means the key that types it on the user's keyboard layout without modifiers, so write `Ctrl+Shift+1` rather than `Ctrl+!`. Each binding is a single combination, never a sequence.
- Every key that no command has goes to the program in the terminal. neno's defaults all hold Ctrl+Shift (or are Ctrl+PageUp/PageDown), because programs rely on the plain Ctrl and Alt keys: Ctrl+P is the previous command in bash, completion in vim and "up" in fzf. Suggest a Ctrl+Shift or Super combination for a new binding; when the user asks for a plain Ctrl or Alt key, bind it and tell them which programs lose it.
- "Quit neno" (`app.quit`, Ctrl+Shift+Q) closes every window and keeps them all for the next start; closing a window by hand forgets that window. Users who rebind Ctrl+Shift+Q for a program can give `app.quit` another key.
- When `neno config check` warns that an ID is old, write the new ID it names.
