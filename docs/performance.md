# Performance budgets

The MVP spec's performance budgets, how each is measured, and on what
machine. `cargo xtask ci perf` measures them all on release builds and
reports each result against its budget (the CI job `perf` runs it and puts
the report in the job summary; locally it prints the report and writes it to
`target/perf/report.md`).

A budget is never relaxed silently. A budget that fails is fixed, or it is
recorded under [Failed budgets](#failed-budgets) with its measurements:
until then the job fails. Changing a budget means changing the spec; a unit
test in `xtask/src/perf.rs` holds the table below to the spec word for word.

## Budgets

| Metric | Target | Measurement |
|---|---:|---|
| Client cold start to first frame, no network | ≤ 300 ms | `cold-start` |
| Client idle RSS, one small terminal | ≤ 80 MiB | `client-idle-rss` |
| Idle worker RSS, per Session | ≤ 10 MiB | `worker-idle-rss` |
| Idle CPU, Client and workers | < 1% of one core | `client-idle-cpu`, `worker-idle-cpu` |
| Stripped `neno-server` | ≤ 15 MiB | `server-size` |
| Stripped Client, including embedded server and fonts | ≤ 50 MiB | `client-size` |
| Local input-to-PTY overhead, p95, excluding network | ≤ 10 ms | `input-to-pty` |
| Attach to a small live Session on a LAN, after authentication | ≤ 500 ms | `attach` |

## Failed budgets

None. Record a failure as a row: the measurement's ID in backticks, what
was measured (every trial), the date and commit, and what is being done
about it.

| Measurement | Measured | Date, commit | Notes |
|---|---|---|---|
