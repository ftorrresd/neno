# 02: Publish on tag push

**What to build:** Pushing a tag `v<version>` runs a release workflow that builds, checks and smoke-runs the Release and puts `neno-linux-x86_64` on the tag's GitHub release: it creates the release from the annotated tag's message (a pre-release when the version has a `-`) or attaches to the one already there, and never replaces an asset the release already has. Running it by hand with a tag finishes a publish that failed. The whole release directory stays a workflow artifact.

**Note:** `master` already has a `.github/workflows/release.yml` (commit e4a2768, pushed from elsewhere) that attaches every file of the release directory to a draft release and leaves publishing to a person. This ticket replaces it with what the spec says: only the published files, and the release created and published by the workflow (a pre-release when the version has a `-`). Keep its good parts: the manual run naming an existing tag, the per-tag concurrency group, `contents: write` only on the publishing job, and the tag passed through the environment.

**Blocked by:** 01 (Name and gather the published executable)

**Status:** ready-for-agent

- [ ] The workflow runs on pushed `v*` tags and on manual runs naming a tag, with write access to contents and one run per tag at a time.
- [ ] The tag reaches the scripts through the environment, never interpolated into them.
- [ ] A missing release is created from the tag's message; an existing one only gets the published files it lacks; existing assets are never replaced.
- [ ] The release directory and its smoke records, without the published copies, are uploaded as a workflow artifact.
- [ ] `ci.yml`'s release job leaves the published copies out of its artifact.
- [ ] The `neno-mvp` spec's "Release artifacts" note and AGENTS.md say what is built and checked and what is published.
