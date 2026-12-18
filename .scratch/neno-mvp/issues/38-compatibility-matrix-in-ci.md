# 38: Compatibility matrix in CI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** CI proves that each Client works with the oldest and the newest `neno-server` it claims to support, built from real release tags.

**Blocked by:** 17 (Update neno-server while Sessions keep their Release), 18 (Move, and Recovery onto the newest Release)

**Status:** resolved

- [x] CI builds `neno-server` from release tags.
- [x] Each Client is tested against its oldest and newest supported Releases.
- [x] The matrix covers the Update prompt decisions, Move, plain-terminal-output sync and older-Client labelling.
- [x] Until two release tags exist, the matrix runs the current tree against itself with two identities, as in ticket 17.

## Comments

- `cargo xtask ci compat [--distro NAME]` (CI job `compat`, per distro, `fetch-depth: 0`): `xtask/src/compat.rs`. Release tags are `v<MAJOR>.<MINOR>.<PATCH>[-pre][+build]`, Release ID = the tag without `v`; each is built from `git archive` by its own tree's `cargo xtask build-server` into `target/compat/<id>/`.
- Matrix: the oldest and newest tags with floor <= ID < the Client's own Release, plus, always, this tree as `0.1.0-0.older` with another snapshot format (the only pair that exercises plain-terminal-output sync across formats until a release changes libghostty-vt). The tests of Releases side by side moved from `ci hosts` to `ci compat` and now pass with the same format too.
- "Each Client": this tree's Client runs the whole matrix; a tag's own Client runs only its older-Client test (`an_older_client_uses_its_own_release_on_*`) against this tree's Release. Older Clients are not run against their own oldest supported Release.
- Unverified: no release tag exists yet, so building from a real tag ran only as `--release HEAD=0.1.0-0.tagged` (same pipeline: git archive, the tree's own build and older-Client test); verified on AlmaLinux 9 only. The GitHub workflow itself was not run (never pushed).
- Resolved: merged into integration/all-specs in 7850105 (branch ticket/M38); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
- Validation (564e0fc, 4beaf2a): `compat::tests::a_release_tag_is_found_and_built_from_its_own_tree` builds from a tag in a scratch repository, so the tag path runs before real tags exist.
