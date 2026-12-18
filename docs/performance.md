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

## Reference machine

The reference machine is the one the CI job `perf` runs on: GitHub's
standard `ubuntu-24.04` runner (x86-64; its size is GitHub's to document).
Every report starts with a line naming the machine it ran on: CPU model,
CPU count, memory, kernel and load average. Results from another machine,
such as a developer's, are comparable only with that line in view.

The latest full run recorded here, on a developer machine shared with
other builds:

- Intel Core Ultra 9 185H, 22 CPUs, 15 GiB memory, WSL2 (Linux 6.18) with
  transparent huge pages on `madvise`, load average about 7.
- Results (2026-12-17, ticket M40, with M39's compressed embedded
  server): cold start 17.0 ms, Client idle RSS 23.1 MiB, worker idle RSS
  4.7 MiB, idle CPU 0.00% (Client) and 0.00% (workers), `neno-server`
  5.3 MiB, Client 29.9 MiB, input-to-PTY p95 0.5 ms, attach 30.3 ms. An
  earlier run at the same load measured input-to-PTY p95 at 0.7 and 3.1 ms
  and cold start at 31 ms: load moves timings by a few milliseconds.

## How each budget is measured

`cargo xtask ci perf` builds the release artifacts, measures their sizes,
then runs `crates/neno/tests/perf.rs` (`NENO_PERF_TESTS=1`) on release
builds. It needs podman (a container Host, as the `hosts` job does), `Xvfb`,
the X11 libraries neno loads (`neno --doctor` lists them), `strip`,
`ssh-keygen` and `ssh-keyscan`. `--sizes-only` measures just the
sizes, with none of those but `strip`.

- **Builds.** The static `neno-server` (`cargo xtask build-server`),
  stripped with `strip --strip-all`; the Client (`cargo build --release -p
  neno`) with that stripped server embedded (`NENO_EMBED_SERVER`), then
  stripped the same way. The release profile is the workspace's.
- **`server-size`, `client-size`.** The stripped files' sizes in MiB.
- **`cold-start`.** The real `neno --connect offline`, where `offline` is an
  ssh_config alias for port 1 on 127.0.0.1 (nothing listens: no network is
  used), with an empty home and no config file, on a private Xvfb whose
  root window is black (`-br`). The test watches over X11 from outside the
  Client: the time from spawning the process until the centre pixel of its
  window is not black. winit's X11 windows have no background, so that is
  the first frame the Client presents. One warm-up launch fills the page
  cache ("cold" means a new process, not a cold disk), then the median of
  10 launches counts.
- **`client-idle-rss`, `client-idle-cpu`.** The real `neno --connect lab`
  on Xvfb at its default window size, logged in with a key file to an
  AlmaLinux 9 container Host, with one Tab attached to a new Session at a
  bash prompt. Once it is attached and has settled for 3 s, its `VmRSS`
  (`/proc/PID/status`; the larger of before and after the idle period) and
  the CPU time it uses over 10 s (`/proc/PID/stat` utime + stime) as a
  share of one core.
- **`worker-idle-rss`, `worker-idle-cpu`.** Three Sessions created with
  the stripped static `neno-server` in a sandboxed home on this computer,
  each a bash at its prompt. After the prompts are reported and 2 s more,
  the largest `VmRSS` of the three workers, and the largest share of one
  core in CPU time over 10 s.
- **`input-to-pty`.** A Client's `AttachedSession` (the client core the
  GUI drives) attached at 80×24 through a local `neno-server bridge` (no
  SSH: "excluding network") to a Session running `cat > /dev/null`. Each
  keystroke goes from the Client through the bridge and the worker into the
  PTY, whose line discipline echoes it; the time until the echo is in the
  Client's replica is an upper bound of the input's way in. 200 keystrokes
  5 ms apart after 20 warm-up ones; the p95 counts.
- **`attach`.** Over one SSH connection to the container Host, already
  logged in (after authentication), with an 80×24 Session that has output
  on its screen and a program running: attaching (a new exec channel, a
  `neno-server bridge`, Hello, Attach and the catch-up) until
  `Bridge::attach` returns with the replica showing the Session, then
  detaching. The median of 10 attaches counts. The link is podman's on
  127.0.0.1, so a LAN adds its round trips (a handful, about 1 ms each).

### Robust on a busy machine

CI runners and developer machines run other work. Load only ever makes a
measurement worse, so:

- CPU use is CPU time the process used, not wall time, and memory is RSS:
  neither depends on other processes.
- A timing over its budget (cold start, input, attach) and an idle CPU
  share over its budget are measured again, up to three trials, and the
  best trial counts. Every trial's figure is in the report, so a budget
  that fails only under load shows as one.
- Timings are judged on medians and p95s, never on single samples.

## Failed budgets

None. Record a failure as a row: the measurement's ID in backticks, what
was measured (every trial), the date and commit, and what is being done
about it.

| Measurement | Measured | Date, commit | Notes |
|---|---|---|---|
