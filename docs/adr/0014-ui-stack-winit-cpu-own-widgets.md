# UI stack: winit 0.31, CPU drawing, and our own widget kit

The Client's UI is built on winit 0.31, pinned to an exact beta. It draws on the CPU, through softbuffer to shared memory, with text from cosmic-text and swash. Every widget is ours. winit 0.31 is the only option that meets every hard need on Linux (X11 and Wayland) and on Windows natively:

- reading images from the clipboard, including on GNOME Wayland
- accepting files dropped onto a window
- IME on every platform
- raw physical keys with left/right modifiers, which the Kitty keyboard protocol needs

CPU drawing also fits the memory and startup budgets best, because no GPU driver is loaded. All winit code sits behind our own small platform module, to contain the beta's API churn.

## Considered options

- **GPUI 0.3.** Its key events carry no physical keys, no left/right distinction and no separate keypad keys, so supporting the Kitty protocol would mean forking its platform layer. It has no CPU renderer on Linux, and it ships no text field or dialog widgets. Zed's widgets and terminal view are GPL.
- **iced.** It has a real widget library. But file drops on Wayland need its unmerged winit 0.31 upgrade, and clipboard images on GNOME work only through X11 compatibility. If that upgrade merges before UI work starts, iced deserves a second look.
- **Compose Desktop.** It would put a Java runtime in the client, miss the memory, startup and size budgets by multiples, need a Kotlin-to-Rust bridge for the terminal core, and run only as an X11 window on Linux.
- **raylib.** It supports only one window per process, has no IME, and is GPU-only.
- **Bevy.** It is a game engine built on winit and wgpu: GPU-only, with breaking changes in every release, and no better widgets than iced.
- **egui, Slint, libcosmic.** egui's key events lose information and it can't accept file drops on Wayland. Slint links fontconfig and can't read images from the clipboard. libcosmic doesn't build on Windows.

## Consequences

- We write the widget kit ourselves: tab strip, text field with IME, buttons, lists, modal dialogs, progress view, and the client-side title bar for GNOME. Screen-reader support comes later through AccessKit.
- On Windows, reading Print Screen-style bitmaps from the clipboard needs a small extra, because winit 0.31 reads only PNG there.
- An optional GPU renderer (wgpu) can be added later and chosen at startup. When it is, we must decide whether libraries that the system's own graphics driver loads (such as `libLLVM` and `libstdc++` in Mesa) count against ADR 0010.
