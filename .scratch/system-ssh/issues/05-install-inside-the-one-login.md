# 05: Install inside the one login

**What to build:** A Host's first connection installs this Client's `neno-server` inside the same `ssh` run (probe, lock, the binary streamed, its SHA-256 checked, an atomic rename) and then starts the mux. A Host with only an older Release gets this one installed, while its Sessions, and new Sessions until an Update, stay on the older Release.

**Blocked by:** 02 (Tracer: a Host through one ssh run)

**Status:** ready-for-agent

- [ ] The bootstrap is POSIX sh built from the existing install scripts, and every failure keeps its install-error explanation.
- [ ] Container tests: a fresh Host installs and connects in one run; a noexec home and a full disk are explained.
- [ ] Container test: a Host holding only an older Release gets this one; old Sessions are served by their own Release's bridge through the mux; new Sessions follow the Update decision.
- [ ] The compatibility matrix covers the older Release served through the mux.
