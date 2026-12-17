# 05: Per-Host Themes

**Spec:** `.scratch/themes/spec.md`

**What to build:** A Host can have its own Theme, so a production Host's window looks different from everything else, chrome included.

**Blocked by:** 02 (Chrome takes its colours from the Theme), neno-mvp 26 (One window per Host, and the host picker)

**Status:** ready-for-agent

- [ ] A `theme` setting in a Host's entry overrides the default for that Host's window, chrome included.
- [ ] A Host without its own Theme uses the default Theme.
- [ ] A Host that is only a `~/.ssh/config` alias can have an entry holding just the alias and its Theme.
- [ ] The configuration skill covers per-Host Themes, and CI checks the examples.
