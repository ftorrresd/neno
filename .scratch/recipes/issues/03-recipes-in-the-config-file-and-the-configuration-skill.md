# 03: Recipes in the config file, and the configuration skill

**Spec:** `.scratch/recipes/spec.md`

**What to build:** Users and their coding agents can define Recipes in the config file, and get them checked before anything opens. The configuration skill documents Recipes, as required by the request for this feature.

**Blocked by:** neno-mvp 19 (Config file and Workspace state), neno-mvp 20 (Configuration skill for coding agents)

**Status:** ready-for-agent

- [ ] Recipe tables in the config file hold a name, an optional default Host and an ordered list of Tabs. Each Tab has a Session name, an optional Host, an optional starting directory, an ordered list of commands and an optional focus flag. There are no environment variables (ADR 0011).
- [ ] Recipe and Tab names use only letters, digits, `-` and `_`.
- [ ] `neno config check` reports, with line numbers: a Tab with no Host and no default, an unknown Host (neither configured nor an ssh_config alias), duplicate Recipe names, duplicate Tab names in a Recipe, more than one focused Tab, and invalid names.
- [ ] `neno config schema` describes Recipes, and Recipes reload when the config file is saved.
- [ ] The configuration skill documents Recipes: the fields, how commands run, reuse, approval, and no reruns after a reboot. It tells agents to prefer a starting directory over `cd` and to put long-running commands last.
- [ ] CI runs every Recipe example in the skill through `neno config check`.
