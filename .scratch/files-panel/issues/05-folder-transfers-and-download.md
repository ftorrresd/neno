# 05: Folder Transfers and Download

**What to build:** Transfers carry folders both ways, keeping their layout. Right-click → Download puts a file or folder in the Downloads folder with the usual progress, Cancel, Retry and overwrite question; a folder over 1,000 files or 1 GiB asks first, naming its size; symbolic links inside a folder are skipped and listed.

**Blocked by:** 01 (Tracer: the menu button and Files)

**Status:** ready-for-agent

- [ ] A new bridge request measures a folder's file count and size.
- [ ] Headless tests download a file and a folder into a sandboxed Downloads folder, ask for a big folder, and ask before overwriting.
- [ ] A container test (`…_on_almalinux_9`) moves a folder both ways on a real Host.
