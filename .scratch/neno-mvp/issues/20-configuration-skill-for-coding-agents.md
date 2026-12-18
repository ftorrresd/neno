# 20: Configuration skill for coding agents

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** neno ships an agent skill that teaches coding agents to edit its configuration correctly, so a user can ask their agent to 'add host dev' instead of editing TOML (ADR 0013).

**Blocked by:** 19 (Config file and Workspace state)

**Status:** resolved

- [x] The skill is a standard SKILL.md, kept in the repository and embedded in the `neno` binary.
- [x] `neno skill install` copies it into Claude Code's skills folder by default, and `--dir` puts it anywhere else.
- [x] The skill tells agents to use `neno config path`, `neno config check` and `neno config schema` rather than guess.
- [x] CI runs every example in the skill through `neno config check`.
- [x] The skill states that it is for agents on the user's desktop. An agent inside a remote Session can't change the Client's configuration.

## Comments

- `--dir DIR` names a skills folder, like the default: the skill goes in `DIR/neno-config/` (Codex: `--dir ~/.agents/skills`). The default is `~/.claude/skills`, Claude Code's documented personal skills folder; `CLAUDE_CONFIG_DIR` isn't honoured, because Claude Code's docs don't say skills move with it.
- Unverified: a real Claude Code or Codex session loading the installed skill and following it (no agent run here). Tests check the installed files, the agentskills.io frontmatter rules, and that every `neno …` command the skill names exists.
- The example check is an integration test of the real binary (`crates/neno/tests/skill_examples.rs`), so CI runs it in the `test` job (`cargo xtask ci test`) rather than a job of its own. Checking the release artifact's examples (the spec's release checks) can reuse it from M39.
- Resolved: merged into integration/all-specs in 7c1bbaf (branch ticket/M20); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Validation (564e0fc, b8c2fa5): `skill::the_skill_says_it_is_for_agents_on_the_users_desktop`.
