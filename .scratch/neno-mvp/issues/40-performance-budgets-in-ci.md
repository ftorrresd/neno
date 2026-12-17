# 40: Performance budgets in CI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Every performance budget in the MVP spec is measured on a documented reference machine, so regressions are visible and no budget is relaxed silently.

**Blocked by:** 15 (Attach to a Session through the bridge (headless)), 25 (Title bar and Tabs)

**Status:** ready-for-agent

- [ ] Benchmarks cover every row of the MVP spec's budget table: cold start, idle memory, idle CPU, binary sizes, input-to-PTY overhead and attach time.
- [ ] The reference machine and the measurement method are documented.
- [ ] CI reports each result against its budget.
- [ ] A failed budget is documented together with its measurements, never silently relaxed.
