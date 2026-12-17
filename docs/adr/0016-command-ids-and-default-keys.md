# Commands have stable IDs, and default keys leave ordinary terminal keys alone

Every neno action is a command with a stable ID, such as `tab.new`, `session.terminate` or `theme.choose`. The command palette, the `[keys]` table in the config file and the configuration skill all use the same IDs. The IDs are part of the config file's format, so a renamed command keeps its old ID as an alias.

The palette opens with Ctrl+Shift+P by default, not Ctrl+P. Ctrl+P already means something in most programs run in a Session:
- previous command in bash, zsh and other readline programs
- keyword completion in vim and neovim
- previous line in nano and emacs
- move up in fzf

A default binding would take Ctrl+P from all of them. Every default shortcut follows the same rule and uses a combination that terminal programs don't rely on, such as Ctrl+Shift. Windows Terminal, WezTerm and Ghostty also open their palettes with Ctrl+Shift+P.

## Consequences

- Anyone who wants Ctrl+P binds the palette command to it with one line in `[keys]`. A command can have several keys. A command bound to no key frees its key for programs in the terminal. `neno config check` reports a key bound to two commands.
- While the palette is open, its own keys win: Up/Down, Ctrl+N/Ctrl+P and Tab/Shift+Tab move through the list. Nothing in the terminal is waiting for keys at that moment.
