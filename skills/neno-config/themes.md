# Theme files

A Theme file adds a Theme of the user's own, or changes a bundled one. Theme files live in the themes folder: `themes/` next to the config file (`neno config path` prints the config file; create the folder if it is missing). neno reads every file there, applies a saved file at once, and keeps a broken file's last good colours while the window shows its error.

Write Theme files with the Steps in SKILL.md: `neno config schema` describes neno's Theme format as `$defs.ThemeFile`, and `neno config check` checks the Theme files too, printing each problem as `FILE:LINE: error: message` (or `warning:`). Finish when it prints `no problems found`.

## Choosing a format

- **A Ghostty theme file**, for a Theme the user found online (the Ghostty project lists about 1,300, and many projects ship a Ghostty port). Save it unchanged, under the name the user should see: neno names it after the whole file name, as Ghostty does, so the file has no extension.
- **A neno Theme**, `<name>.toml`, for a Theme written from scratch or from colours the user gives. Only this format can set neno's own window colours (`[chrome]`) and state light or dark (`appearance`).

A Theme file with the name of a bundled Theme replaces it (names compare without regard to case): write `themes/dracula.toml` to adjust Dracula. To use a new Theme, set the config file's `theme` to its name, without `.toml`.

## neno's format

For "make a dark red Theme for production":

```toml themes/prod-red.toml
background = "#2b0b0e"
foreground = "#f2dede"
cursor = "#ff8080"
selection-background = "#6e2028"

[palette]
1 = "#ff5f5f"
9 = "#ff8787"
```

and `theme = "prod-red"` at the top of the config file to use it.

- Colours are `"#rrggbb"`. Only `background` and `foreground` are required. `[palette]` sets terminal colours by index (0–255, usually 0–15); the indexes left out keep xterm's standard colours. For a Theme the user will read all day, give all of 0–15, so that programs' colours fit the background.
- Without selection colours, selected text swaps foreground and background.
- neno works out its window colours (title bar, Tabs, dialogs, the command palette) from the terminal colours, with readable text. Leave `[chrome]` out unless the user asks for a particular window colour.
- Without `appearance`, programs that ask are told light or dark from the background's brightness. Write `appearance` only when that guess is wrong for the Theme.

To colour neno's window explicitly, give the colours in `[chrome]` (`neno config schema` lists its keys). Give each `-text` colour with its background, and keep them at least 4.5:1 apart: `neno config check` warns about text below that contrast.

```toml themes/harbour.toml
background = "#0b2230"
foreground = "#d8e4ea"

[chrome]
title-bar = "#5a1e2a"
title-bar-text = "#fff0d0"
tab-strip = "#5a1e2a"
tab-text = "#fff0d0"
```

## Ghostty theme files

neno reads these lines of a Ghostty theme file: `palette = N=#rrggbb`, `background`, `foreground`, `cursor-color`, `cursor-text`, `selection-background` and `selection-foreground`. A file as downloaded may hold other Ghostty settings (fonts, window settings); neno ignores them, and `neno config check` lists each as a warning. When the user wants a clean check, delete those lines and keep the colour lines.

```text themes/Harbour-Night
palette = 0=#0b2230
palette = 1=#e06c75
palette = 2=#98c379
palette = 3=#e5c07b
palette = 4=#61afef
palette = 5=#c678dd
palette = 6=#56b6c2
palette = 7=#d8e4ea
background = #0b2230
foreground = #d8e4ea
cursor-color = #61afef
selection-background = #1f4a63
selection-foreground = #ffffff
```
