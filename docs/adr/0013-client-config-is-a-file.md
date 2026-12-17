# Client configuration is a hand-editable TOML file, with a skill for coding agents

The spec planned bundled SQLite for the Client's hosts, layouts and settings, plus a settings screen. The data is tiny, and every widget in the UI is ours to build, so:

- Hosts and settings live in one TOML file. Users can edit it by hand, and neno reloads it whenever it is saved. A Host can also be just an alias from `~/.ssh/config`.
- The Workspace (which Host windows are open and which Sessions their tabs show) is a small state file that neno rewrites atomically.
- There is no SQLite anywhere in neno. The server side is covered by ADR 0005.
- The MVP has no settings screen. A command-palette entry shows where the settings file is. The host picker keeps a small "Add host" form. A settings screen comes after the MVP.
- The project ships an agent skill that teaches coding agents to edit neno's configuration correctly. That way, a user who would rather not edit TOML can ask their agent to do it.

## The configuration skill

- **Format:** a standard `SKILL.md`, readable by Claude Code, Codex and other coding agents. It lives at `skills/neno-config/SKILL.md` in the repository and is also embedded in the `neno` binary.
- **Commands it tells agents to use instead of guessing:**
  - `neno config path` prints where the file is.
  - `neno config check` validates the file and reports errors with line numbers.
  - `neno config schema` prints the file's JSON Schema.
- **Installation:** `neno skill install` copies the skill into Claude Code's skills folder by default, and `--dir` puts it anywhere else.
- **When it is written:** once the configuration format exists, in the first client milestone. CI runs the skill's examples through `neno config check`, so the skill cannot drift from the real format.
- **Scope:** the skill is for agents on the user's desktop computer. An agent running inside a remote Session cannot change the Client's configuration.
