# Themes: a checked catalogue in TOML, Ghostty theme files read as-is, never switched by the desktop

A Theme colours both the terminal and neno's own window: tabs, title bar, dialogs and the command palette. One Theme applies to every Host unless a Host sets its own. Three choices here would surprise someone who knows Ghostty:

- **neno bundles about 40 Themes, not about 1,300.** Ghostty bundles the iTerm2-Color-Schemes collection. Its licence covers the collection, but says each theme's copyright belongs to that theme's author, so bundling all of it would mean about 1,300 licence reviews (ADR 0007). neno instead bundles 11 families whose licences have been checked, each taken from its official source: Dracula, Tokyo Night, Rosé Pine, Catppuccin, Gruvbox, Everforest, Kanagawa, One, GitHub, Solarized and Nord. All are MIT. Tokyo Night comes from the MIT VS Code original, not the Apache-2.0 neovim port. Nord ships dark only, because the light variants appear to be unofficial.
- **neno's own Theme format is TOML, and neno also reads Ghostty theme files unchanged.** TOML matches the config file, so `neno config check`, the JSON Schema and the configuration skill cover Themes too, and a TOML Theme can carry chrome colours and an explicit light or dark value. Reading Ghostty's line format as well means any community Theme, or any project's Ghostty port, works once its file is dropped into the themes folder next to the config file. A user Theme with the same name as a bundled one replaces it.
- **Themes never follow the desktop's light or dark mode.** The user chooses the Theme, and it doesn't change when the desktop switches. Programs that ask whether the terminal is light or dark get the active Theme's answer (ADR 0006).

The default Theme is Tokyo Night.

## Consequences

- neno never reads the desktop's appearance setting. winit's built-in GNOME title bar (the `wayland-csd-adwaita` feature) is turned off: neno draws its own title bar in the Theme's colours, and that feature runs the external `dbus-send` program.
- Chrome colours are worked out from the terminal colours unless a TOML Theme states them. Worked-out text colours are adjusted to at least WCAG 4.5:1 contrast, so no Theme can make the chrome unreadable. Ghostty theme files always get worked-out chrome, and are judged light or dark by background brightness.
- Background transparency, blur and background images are not part of Themes.
