# 38: Compatibility matrix in CI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** CI proves that each Client works with the oldest and the newest `neno-server` it claims to support, built from real release tags.

**Blocked by:** 17 (Update neno-server while Sessions keep their Release), 18 (Move, and Recovery onto the newest Release)

**Status:** ready-for-agent

- [ ] CI builds `neno-server` from release tags.
- [ ] Each Client is tested against its oldest and newest supported Releases.
- [ ] The matrix covers the Update prompt decisions, Move, plain-terminal-output sync and older-Client labelling.
- [ ] Until two release tags exist, the matrix runs the current tree against itself with two identities, as in ticket 17.
