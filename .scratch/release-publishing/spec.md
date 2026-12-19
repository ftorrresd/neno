# Release publishing and the install script

Status: ready-for-agent

How a Release reaches users: what its GitHub release carries, what those files are called, and the `curl | sh` script that installs the Client. It uses the vocabulary in GLOSSARY.md. It changes the "Release artifacts" note of the `neno-mvp` spec: every artifact is still built and checked, but only the Client is published.

## Problem Statement

neno 0.0.1's GitHub release carries eight files: `neno`, `neno-server`, two `.debug` files, `LICENSES`, `manifest.json`, `sbom.cdx.json` and `SHA256SUMS`. Someone who wants to try neno has to work out which one to download. The names don't say which operating system or processor they are for, and won't once a Windows Client exists. The files were uploaded by hand, so the next release depends on someone remembering to upload the right ones. There's also no quick way to install neno: you download a 32 MiB file, make it executable, put it somewhere on PATH, and find out only when you run it that your glibc is too old.

## Solution

Every pushed release tag `v<version>` publishes its Release by itself. The tag's GitHub release carries one file, the Client, named for its platform: `neno-linux-x86_64`. Everything else the packaging builds (debug symbols, the manifest, checksums, licence notices, the SBOM, the standalone `neno-server`) is kept as a workflow artifact.

One command installs neno for the current user, with no root:

    curl -fsSL https://raw.githubusercontent.com/ftorrresd/neno/master/install.sh | sh

The script checks the machine can run neno before downloading anything. It verifies the download against the SHA-256 that GitHub records and runs it once before replacing anything. It puts `neno` in `~/.local/bin`. Running it again installs a newer neno. The README says all of this in a few lines.

## User Stories

1. As a Linux desktop user, I want to install neno with one command copied from the README, so that I can try it in under a minute.
2. As a user, I want the installer to need no root, sudo or package manager, so that I can install neno on a work laptop I don't administer.
3. As a user, I want neno installed into `~/.local/bin` by default, so that it lands where my other per-user programs already are.
4. As a user, I want to choose another directory with `NENO_INSTALL_DIR`, so that I can keep neno wherever I keep my tools.
5. As a user, I want to install a particular release with `NENO_VERSION=0.0.2`, so that I can stay on a version I know or go back to one.
6. As a user, I want `NENO_VERSION` to accept `0.0.2` and `v0.0.2` alike, so that I don't have to remember which form the script wants.
7. As a user, I want the installer to install the latest release when I name none, so that the README's command always gives me the current neno.
8. As a user on an ARM64 machine, I want the installer to stop at once and say neno is built for x86_64 only, so that I don't download 32 MiB I can't run.
9. As a user on macOS or another operating system, I want the installer to say neno runs on Linux, so that I know at once it isn't for my machine.
10. As a user on an older distribution, I want the installer to say neno needs glibc 2.34 or newer and name distributions that have it, so that I know what would work.
11. As a user on a musl-based distribution, I want the installer to say neno needs glibc, so that I don't get an unreadable loader error later.
12. As a user, I want the download checked against the SHA-256 GitHub records for it, so that a corrupted or truncated download never gets installed.
13. As a user, I want a download whose SHA-256 differs to be refused with both checksums shown and nothing installed, so that I can see what happened and my existing neno is untouched.
14. As a user behind a shared address that has used up GitHub's API limit, I want the install to go ahead with a clear note that only HTTPS vouched for the download, so that a rate limit doesn't stop me.
15. As a user, I want the installer to run the downloaded neno once (`--version`) before installing it, so that a file that can't run here never replaces a working neno.
16. As a user whose install directory is on a noexec filesystem, I want the installer to say the downloaded neno doesn't run there, so that I can choose another directory.
17. As a user, I want the new neno to replace the old one in a single rename, so that an interrupted install never leaves a half-written `neno`.
18. As a user who interrupts the installer, I want its temporary file removed, so that my bin directory stays clean.
19. As a user, I want to be told when the install directory isn't on my PATH, with the line to add, so that `neno` works in my next shell.
20. As a user with another `neno` earlier on my PATH, I want to be told which one runs first, so that I'm not confused when the old version still starts.
21. As a user installing a newer neno while neno is running, I want to be told the running one keeps its version until I quit it (Ctrl+Shift+Q), so that I know why nothing changed yet.
22. As a user, I want the installer to say which release it is downloading and from where, so that I know exactly what I'm getting.
23. As a user, I want the installer to work when piped to `sh` on Debian and Ubuntu, where `sh` is dash, so that the README's command works on every distribution.
24. As a user, I want a download cut short to run nothing, so that a partial script can't do half an install.
25. As a user who asks for a release older than 0.0.2, I want a short message saying that release has no `neno-linux-x86_64` and pointing to the releases page, so that I can download it by hand.
26. As a user who prefers not to pipe scripts to a shell, I want the README to say I can download `neno-linux-x86_64` from the releases page and make it executable, so that I can install by hand.
27. As a user, I want the README to say how to remove neno (`rm ~/.local/bin/neno`) and that my Hosts keep their `neno-server` and Sessions, so that I know what uninstalling does and doesn't touch.
28. As a user looking at a release page, I want to see only the file I need, named for my platform, so that I don't have to guess between eight files.
29. As a user, I want release file names without a version number, so that a link to the latest release's Client never changes.
30. As a future Windows user, I want the Windows Client to follow the same naming (`neno-windows-x86_64.exe`), so that I can find my file the same way.
31. As a maintainer, I want pushing a tag `v<version>` to build, check, smoke-run and publish the Release by itself, so that publishing never depends on remembering which files to upload.
32. As a maintainer, I want publishing refused when the tag's version differs from the workspace's version, so that no binary ever reports a version other than its tag's.
33. As a maintainer, I want a tag that isn't a release tag (`v<MAJOR>.<MINOR>.<PATCH>[-pre][+build]`) refused, so that a stray `v` tag never publishes anything.
34. As a maintainer, I want the GitHub release created from my annotated tag's message when I haven't made one, so that the tag message is the release notes.
35. As a maintainer who already made the release page by hand, I want the workflow to attach the Client to it, so that I can write the notes first if I want to.
36. As a maintainer, I want a version containing `-` (such as `0.0.2-rc.1`) published as a pre-release, so that the installer's "latest" skips it.
37. As a maintainer, I want to run the publishing again for a tag by hand, so that a publish that failed halfway can be finished.
38. As a maintainer, I want a rerun to add only the files the release lacks and never replace one already published, so that a link people have used never starts serving different bytes.
39. As a maintainer, I want the full release directory (debug symbols, manifest, `SHA256SUMS`, `LICENSES`, SBOM, the standalone `neno-server`) kept as a workflow artifact, so that I can symbolise a crash report for 90 days.
40. As a maintainer, I want `cargo xtask ci release --tag v<version>` to produce locally exactly what the workflow publishes, so that I can check a release before pushing its tag.
41. As a developer, I want the install script tested against a fake release on disk with no network, so that changes to it are checked by `cargo test`.
42. As a developer, I want a test to fail when the published file's name and the names in the install script or README disagree, so that a rename can't break the install command unnoticed.

## Implementation Decisions

- **The published names live in the packaging tool.** It holds one list of what a GitHub release carries: each published artifact and its published name, `<program>-<os>-<arch>`, with `.exe` on Windows and no version. Today the list has one entry, the Client as `neno-linux-x86_64`. The standalone `neno-server` is not on it.
- **The release command takes a tag.** `cargo xtask ci release` gains `--tag TAG`, which conflicts with `--release-id`.
  - It derives the Release ID from the tag with the compatibility matrix's existing rule: the tag without its `v`, and only for a release tag.
  - It refuses a tag whose version, build metadata aside, differs from the workspace's version.
  - After packaging, checking and smoke-running, it copies each published artifact, under its published name and executable by all, into a directory beside the release directory (emptied first). It prints that directory.
  - Without `--tag` it does the same for the dev Release ID, so a CI run shows what a tag would publish.
- **A release workflow of its own,** separate from the CI workflow.
  - **Triggers:** a pushed tag `v*`, and a manual run that names a tag.
  - **Build:** it checks out the tag and runs `cargo xtask ci release --tag`.
  - **Workflow artifact:** it uploads the release directory and its smoke records as a workflow artifact, kept 90 days, without the published copies.
  - **Publishing:** if the tag has no GitHub release, it creates one from the annotated tag's message, marked as a pre-release exactly when the version contains `-`, with the published files. If the release exists, it uploads only the published files the release lacks, and never replaces an existing asset.
  - **Permissions and concurrency:** it needs write access to the repository's contents and runs one publish per tag at a time.
- **The CI workflow is unchanged,** except that its release job's artifact leaves out the published copies, which duplicate files already in it.
- **The install script** is `install.sh` at the repository root, in POSIX sh. Its whole body is a function called on the last line.
  - **Settings:**
    - `NENO_VERSION`: a version with or without `v`; `latest` is the default.
    - `NENO_INSTALL_DIR`: the directory; the default is `~/.local/bin`.
    - `NENO_RELEASES_URL` and `NENO_API_URL`: where releases and their API records are read. The defaults are the repository's GitHub releases and GitHub's REST API. They exist for tests and mirrors and are documented only in the script's header.
  - **Platform checks, before any download:** the system is Linux, the machine is `x86_64` (or `amd64`), and `getconf GNU_LIBC_VERSION` reports glibc 2.34 or newer. Each failure names what was found, and the glibc message names AlmaLinux 9, Ubuntu 22.04 and Debian 12.
  - **Which release:** for the latest release, it reads the latest release's record from the API and downloads from that record's tag, so the checksum and the file come from the same release. If the record can't be read, it downloads from the latest-release link and says the file is unchecked. For a named version, it reads that tag's record and downloads from that tag.
  - **Checksum:** it reads the asset's SHA-256 from the release record's `digest` and accepts only 64 hex digits. When there is one, `sha256sum` must agree, or the script stops with both values and installs nothing.
  - **Installing:** it downloads into a temporary file inside the install directory and makes it executable. It runs it with `--version` and expects output starting `neno `. Then it renames it over `neno` in one step. The temporary file is removed on any exit or signal.
  - **A missing asset** (an HTTP error) stops the script with a short message: releases before 0.0.2 have no `neno-linux-x86_64`, so download from the releases page.
  - **Messages** go to stderr, prefixed `neno install:`. They cover:
    - the release and URL being downloaded;
    - the install directory missing from PATH, with an `export PATH=…` line;
    - another `neno` earlier on PATH;
    - when an existing install was replaced, that a running neno keeps its version until quit with Ctrl+Shift+Q.
- **The README** gets a very short Install section:
  - the requirements (x86_64 Linux, glibc 2.34 or newer, Wayland or X11);
  - the command, and that it works from 0.0.2 on;
  - `NENO_VERSION` and `NENO_INSTALL_DIR`;
  - run it again to install a newer neno;
  - the manual download of `neno-linux-x86_64`;
  - `rm ~/.local/bin/neno` to uninstall, which leaves Hosts' `neno-server` and Sessions alone.

  It never calls installing a newer Client an "Update": in the glossary, an Update is a `neno-server` Release on a Host.
- **Docs:** the `neno-mvp` spec's "Release artifacts" note says what is built and checked versus what is published. AGENTS.md gets a short note on the release workflow, `--tag`, the published names and the install script and its test. There is no ADR and no glossary change.
- **v0.0.1 stays as it is.** Its assets are neither renamed nor deleted.

## Testing Decisions

- A good test runs the real thing and asserts what a user or maintainer would observe. For the script, that means its exit status, its messages, the installed file's bytes and mode, and what is left in the install directory. For the packaging tool, it means the files a release publishes and the errors a bad tag gets. No test asserts the script's internal steps.
- **The install script's seam is the script itself,** run by `sh` as a process. It runs against a fake release laid out on disk and reached through `file://` URLs in `NENO_RELEASES_URL` and `NENO_API_URL`, with fake `uname` and `getconf` first on PATH to stand in for other platforms. The "Client" is a small shell script that prints `neno <version>`, or fails. Cases:
  - **Fresh install:** the latest release goes into `~/.local/bin`, with mode 755 and the release's bytes.
  - **Choosing a version:** a version named with and without `v`.
  - **Checksums:** a wrong SHA-256 is refused and nothing is installed. With no SHA-256 (the API record missing, the latest-release link used), the install goes ahead with its note.
  - **Wrong machine:** ARM64, a non-Linux system, an old glibc and no glibc each stop before any download.
  - **Bad downloads:** a download that won't run leaves an existing install untouched. A release without the asset gets the pre-0.0.2 message.
  - **Replacing:** an existing install is replaced and the running-neno note shown.
  - **Clean-up:** no temporary file is left behind in any case.

  These tests live with the packaging tool's tests and run in `cargo test --workspace`. They need `sh`, `curl` and `sha256sum` and nothing from the network.
- **The packaging tool's seam is its public functions,** unit-tested:
  - the tag rule: accepted tags, tags that aren't release tags, and a stale workspace version;
  - publishing a release directory: exactly the published names, with the artifacts' bytes and mode 755, replacing an earlier run's directory;
  - the README and install script naming the published file and showing the install command.
- **Prior art:** the packaging tool's existing unit tests (release IDs, manifest and `SHA256SUMS` problems, temporary directories through `tempfile`). The ELF audit's tests build files in temporary directories. `neno-server`'s tests drive the real binary in a sandboxed directory tree.
- **Not covered by a test:** the workflow itself, the GitHub release page and the API's rate limit. `cargo xtask ci release --tag` reproduces locally everything before the upload. The first tag pushed after this lands (0.0.2) is the workflow's first real run.

## Out of Scope

- Windows, ARM64 and other platforms' builds. Only the naming leaves room for them.
- Archives or compression of the published files. The Client is published as a plain executable, 32 MiB.
- Publishing the standalone `neno-server`, debug symbols, the manifest, `SHA256SUMS`, `LICENSES` or the SBOM. The binary prints its own licence notices (`neno licenses`).
- Keeping debug symbols longer than the workflow artifact's 90 days.
- Signing releases, and checking anything beyond GitHub's recorded SHA-256 and HTTPS.
- A desktop entry and icon, so that neno appears in app launchers: a ticket of its own.
- A self-updater for the Client, distribution packages (rpm, deb, AUR) and an uninstall script.
- Holding publication until every CI job passes on the tag.
- Changing v0.0.1's assets.

## Further Notes

- **v0.0.1 has no `neno-linux-x86_64`,** so the README's command works only once 0.0.2 is published. Until then, the latest release gets the pre-0.0.2 message.
- **GitHub's REST API allows 60 unauthenticated requests an hour per address.** That's why the checksum is best-effort, and the script says so when it has none.
- **Rebuilding for symbols:** builds use pinned toolchains and a builder image pinned by digest, so symbolising a crash in a Release older than 90 days means rebuilding from its tag and comparing hashes with the published file.
- **An earlier draft exists** in the worktree `../neno-wt-release-assets` (branch `release/publish-executables`, uncommitted). It differs from this spec: it publishes `neno-server` as well, has no pre-0.0.2 message, has no README section, workflow or install-script test, and isn't committed. Start from it or from master.
