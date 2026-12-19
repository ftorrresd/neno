# 01: Edit config file

**What to build:** "Edit config file" (`config.edit`) opens the config file in `$VISUAL`, else `$EDITOR`, else `vi`, else `nano`, in a new Tab on the Local Host in the current Window. The Tab closes when the editor exits, and a missing file is created first with a short header. `config.show_path` keeps working in `[keys]` and now edits.

**Blocked by:** local-host 01 (Tracer: neno opens on the Local Host), many-hosts-per-window 02 (Tracer: one Window, two Hosts)

**Status:** ready-for-agent

- [ ] The editor is chosen from the Client's environment; with none available, today's location dialog appears.
- [ ] The worker types `exec <editor> '<path>'` at the new Session's prompt; arguments in the editor setting work, and the path is quoted.
- [ ] A missing file and its folder are created with the header; an existing file is never touched.
- [ ] Headless tests with a fake editor cover each fallback, a path with a space, the Tab closing and the saved setting applied.
- [ ] The palette lists "Edit config file" only; the configuration skill and AGENTS.md mention it.
