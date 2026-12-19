# Changes and Files are worked out on the Host, with the Host's own git

The Panel shows Changes (git comparisons) and Files (a file tree) for a Tab's working directory, which lives on the Tab's Host. `neno-server` lists directories, reads files and runs the Host's own `git` there, answering the Client through the bridge. Only results cross the link: the Client never copies a repository or a tree to compute anything itself. Changes only reads the repository. It never stages, commits, checks out or fetches, and it runs `git` so that it takes no locks. The user's git config and `.gitattributes` apply, as they do for `git diff` in the Tab. This reverses the `neno-mvp` spec's "integrated remote file browser: P1 or later".

## Considered Options

- **A git implementation inside `neno-server` (gitoxide).** It works where `git` isn't installed, but makes the static `neno-server` bigger, covers git's diff and status options less completely, and ignores the user's git config.
- **Computing in the Client from copied files.** This means moving whole trees over the link for every refresh.

## Consequences

- **Where git is missing:** Changes says `git` isn't installed on the Host. Files still works, without git's marks or dimming. The container test Hosts gain `git`.
- **Older Releases:** the requests belong to this Client's Release, which is always installed on a Host it connects to (ADR 0018), so they work whatever Release a Tab's Session runs on.
- **Diffs follow the user's config:** external diff tools are turned off so that the output can be parsed. textconv filters still apply, as they would in the user's own `git diff`.
