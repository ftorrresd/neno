# The Linux Client may load the desktop display libraries

FR-023 first allowed only glibc as a runtime dependency for both executables. That rules out every Rust UI toolkit we checked: GPUI and winit both need `libxkbcommon`, the Wayland or X11 client libraries, and a GPU API. A Windows Client is planned, so one UI codebase across Linux and Windows matters more than a libc-only Linux binary.

The Linux Client may therefore load:
- glibc and `libgcc_s`
- `libwayland-client`, `libwayland-egl` and `libwayland-cursor`
- `libxkbcommon` and `libxkbcommon-x11`
- the `libxcb` / `libX11` family
- `libEGL` / `libGL` and `libvulkan`

Loading them at runtime is preferred, so that `neno --version` and `neno --doctor` work without a display and can report what is missing.

Still bundled or forbidden: TLS and crypto libraries, SQLite, fontconfig, FreeType, `libstdc++`, GTK, Qt, D-Bus libraries, and any other application library. On Windows the rule is system DLLs only. `neno-server` is unchanged (ADR 0002).

## Platform scope

Linux now and Windows later, from one UI codebase. macOS is not planned. A toolkit that also runs there is a bonus, not a requirement.
