# 03: The install script and README

**What to build:** `curl -fsSL https://raw.githubusercontent.com/ftorrresd/neno/master/install.sh | sh` installs the Client into `~/.local/bin`, after checking for Linux, x86_64 and glibc 2.34 or newer, verifying the SHA-256 GitHub records when it can, and running `neno --version`. The README gets a very short Install section.

**Blocked by:** 01 (Name and gather the published executable)

**Status:** ready-for-agent

- [ ] The script is POSIX sh with its body in a function called on the last line; it reads `NENO_VERSION` and `NENO_INSTALL_DIR`, and `NENO_RELEASES_URL` and `NENO_API_URL`, which only its header documents.
- [ ] Another system, another architecture, no glibc or a glibc older than 2.34 stop it before any download, naming what it found.
- [ ] A wrong SHA-256 or a download that doesn't run installs nothing; a missing SHA-256 is noted; the install is a single rename; no temporary file is left behind.
- [ ] A release without `neno-linux-x86_64` gets a short message: releases before 0.0.2 have none; download from the releases page.
- [ ] It says when the install directory isn't on PATH, when another `neno` comes first on PATH, and when a running neno keeps its version until quit.
- [ ] The README's Install section gives the requirements, the command (working from 0.0.2 on), the two settings, "run it again to install a newer neno", the manual download and how to uninstall.
- [ ] An xtask test runs the script against a fake release on disk for every case in the spec, and a test keeps the README and the script naming the published file.
