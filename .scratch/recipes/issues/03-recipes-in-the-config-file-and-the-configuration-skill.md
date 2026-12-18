# 03: Recipes in the config file, and the configuration skill

**Spec:** `.scratch/recipes/spec.md`

**What to build:** Users and their coding agents can define Recipes in the config file, and get them checked before anything opens. The configuration skill documents Recipes, as required by the request for this feature.

**Blocked by:** neno-mvp 19 (Config file and Workspace state), neno-mvp 20 (Configuration skill for coding agents)

**Status:** resolved

- [x] Recipe tables in the config file hold a name, an optional default Host and an ordered list of Tabs. Each Tab has a Session name, an optional Host, an optional starting directory, an ordered list of commands and an optional focus flag. There are no environment variables (ADR 0011).
- [x] Recipe and Tab names use only letters, digits, `-` and `_`.
- [x] `neno config check` reports, with line numbers: a Tab with no Host and no default, an unknown Host (neither configured nor an ssh_config alias), duplicate Recipe names, duplicate Tab names in a Recipe, more than one focused Tab, and invalid names.
- [x] `neno config schema` describes Recipes, and Recipes reload when the config file is saved.
- [x] The configuration skill documents Recipes: the fields, how commands run, reuse, approval, and no reruns after a reboot. It tells agents to prefer a starting directory over `cd` and to put long-running commands last.
- [x] CI runs every Recipe example in the skill through `neno config check`.

## Comments

- Format: `[recipes.<name>]` (`host` = the default Host) with `[[recipes.<name>.tabs]]` (`name`, `host`, `directory`, `commands`, `focus`). A Tab's `name` is both its Tab name (what reuse matches on) and the name of the Session it creates; there is no separate Session-name key.
- Duplicate Recipe names are TOML duplicate keys, so `neno config check` reports them as a syntax error (with line and column, now naming the key: ``duplicate key `api` ``), which stops the other checks of that file.
- An "ssh_config alias" is a concrete name on a `Host` line (Included files too; no `*`/`?` patterns, negated names or `Match` blocks): a Host that only a wildcard pattern matches must be added under `[hosts]`. If `~/.ssh/config` can't be read, Recipes naming non-`[hosts]` Hosts are errors whose message gives the reason.
- Added checks beyond the list: a Recipe needs at least one Tab; commands must be one line without control characters and not blank (the runner types one command per prompt); `directory` must not be blank.
- API change for later tickets: `Config::parse` and `config::load` take a `CheckContext` (the ssh_config aliases); `LiveConfig::load` reads the current user's `~/.ssh/config` and re-checks when the aliases change.
- Reload on save is verified at `LiveConfig`/`ConfigWatcher` (no window yet); regenerating `recipe.open.<name>` commands on reload is left to recipes 05, and the skill doesn't mention `neno --recipe` until 05 adds the flag.
- Resolved: merged into integration/all-specs in 46e3bd3 (branch ticket/R03); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
- Validation (564e0fc, 292d1b5): `skill::the_skills_recipes_text_mentions_approval_reboots_and_directory`.
