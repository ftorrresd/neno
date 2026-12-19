# 01: Name and gather the published executable

**What to build:** `cargo xtask ci release --tag v<version>` builds, checks and smoke-runs the Release under the Release ID the tag gives, refuses a tag that isn't a release tag or doesn't name the workspace version, and copies the Client into a directory beside the release directory as `neno-linux-x86_64`. Without `--tag` it does the same for the dev Release ID, so any CI run shows what a tag would publish.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] The packaging tool keeps one list of published artifacts and their names; it holds only the Client, as `neno-linux-x86_64`.
- [ ] `--tag` with `--release-id` is refused; tags such as `vnext` or `v0.2` are refused; `v0.0.3` on a workspace at 0.0.2 is refused, naming both versions.
- [ ] The published directory is emptied first and holds exactly the published names, with the artifacts' bytes and mode 755.
- [ ] Unit tests cover the tag rule and the published directory, and `cargo test -p xtask` passes.
- [ ] The xtask usage text and the packaging module's docs describe `--tag` and the published directory.
