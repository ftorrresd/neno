# 20: Configuration skill for coding agents

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** neno ships an agent skill that teaches coding agents to edit its configuration correctly, so a user can ask their agent to 'add host dev' instead of editing TOML (ADR 0013).

**Blocked by:** 19 (Config file and Workspace state)

**Status:** ready-for-agent

- [ ] The skill is a standard SKILL.md, kept in the repository and embedded in the `neno` binary.
- [ ] `neno skill install` copies it into Claude Code's skills folder by default, and `--dir` puts it anywhere else.
- [ ] The skill tells agents to use `neno config path`, `neno config check` and `neno config schema` rather than guess.
- [ ] CI runs every example in the skill through `neno config check`.
- [ ] The skill states that it is for agents on the user's desktop. An agent inside a remote Session can't change the Client's configuration.
