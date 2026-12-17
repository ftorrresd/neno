# Themes

Status: ready-for-agent

Part of the neno MVP, milestone 3 (GUI). It uses the vocabulary in GLOSSARY.md and follows ADRs 0006, 0013, 0014, 0015 and 0016. The Theme picker runs inside the command palette, which is specified separately in the `command-palette` spec.

## Problem Statement

I use the same colour theme everywhere: in my editor, my other terminals and my prompt. A terminal with one fixed look clashes with all of that, and I stop wanting to use it.

- **My favourite Theme isn't there.** I want Dracula, Tokyo Night or Rosé Pine without hunting down files and converting them.
- **Every Host window looks the same.** With several Host windows open, nothing tells me at a glance which one is production, and typing into the wrong window is dangerous.
- **Programs pick the wrong colours.** vim, neovim, delta and similar programs ask the terminal what colours it uses and whether it's light or dark. If the answer doesn't match what I see, they choose colours that clash with my background or are unreadable on it.
- **Community Themes exist in other formats.** There are hundreds of Themes in Ghostty's format, and I want to drop one in and use it.
- **Changing colours must not undo my own setup.** Some of my shells set colours themselves (base16-shell, pywal). Switching Theme shouldn't wipe that out.

## Solution

A Theme colours both the terminal and neno's own window: tab strip, title bar, dialogs, command palette and Control bar.

- **Bundled Themes.** neno bundles about 40 Themes from 11 well-known families and starts in Tokyo Night.
- **Choosing.** I choose a Theme from the command palette. Each one previews live as I move through the list. Esc puts the previous Theme back; Enter keeps the highlighted one, for this Host or for all Hosts, and saves it to my config file.
- **Per Host.** Any Host can have its own Theme, so production can look different from everything else.
- **My own Themes.** I can add Theme files to a folder next to my config file. They can be neno's TOML format or Ghostty theme files exactly as downloaded.
- **Independent of the desktop.** My Theme never changes when the desktop switches between light and dark.
- **Programs.** Programs in my Sessions get my Theme's colours and its light or dark answer, and programs that asked are told when I switch. Colours that a program set itself survive a switch.

## User Stories

### Bundled Themes and the default

1. As a neno user, I want Themes from Dracula, Tokyo Night, Rosé Pine, Catppuccin, Gruvbox, Everforest, Kanagawa, One, GitHub, Solarized and Nord bundled, so that I can use my favourite without downloading anything.
2. As a user of a Theme family, I want its light and dark variants bundled where they officially exist (for example Catppuccin Latte, Frappé, Macchiato and Mocha), so that I can pick the variant I use elsewhere.
3. As a new user, I want neno to start in Tokyo Night, so that it looks good before I configure anything.
4. As a redistributor of neno, I want every bundled Theme's source and licence recorded and included in neno's licence notices, so that redistribution obligations are met.

### Choosing a Theme

5. As a user, I want a "Theme…" command in the command palette that lists every available Theme, so that I can find one by typing part of its name.
6. As a user, I want each Theme previewed live in the current window as I move through the list, so that I can compare before choosing.
7. As a user, I want Esc to put the previous Theme back, so that browsing never changes anything by accident.
8. As a user, I want Enter to keep the highlighted Theme and save it to my config file, so that my choice survives restarts.
9. As a user, I want the picker to ask whether the Theme is for this Host or for all Hosts, so that one command covers both cases.
10. As a user who edits the config file by hand, I want my comments and formatting kept when neno saves a Theme choice, so that the file stays mine.
11. As a user, I want to set the Theme by name in the config file, so that I can configure neno without the picker.
12. As a user, I want a Theme chosen for all Hosts to apply to every open window without a Theme of its own, so that one choice is enough.

### Per-Host Themes

13. As a user with production Hosts, I want a Host to have its own Theme, so that I can tell its window apart at a glance and never type into the wrong one.
14. As a user, I want a Host without its own Theme to use the default Theme, so that I only configure the exceptions.
15. As a user whose Host is only an alias in `~/.ssh/config`, I want choosing "this Host" to add a minimal entry to neno's config file holding just the alias and the Theme, so that my `~/.ssh/config` is never touched.
16. As a user, I want the whole window to change with the Theme (tab strip, title bar, dialogs, command palette and Control bar), so that the window looks like one piece.

### Readable chrome

17. As a user, I want neno's own text to stay readable in every Theme, so that a low-contrast Theme never hides Tab names or dialog text.
18. As a user, I want Alert markers and the read-only Control bar coloured from the Theme, so that they fit in and still stand out.
19. As a Theme author, I want to set chrome colours explicitly in a TOML Theme, so that I can fine-tune neno's window beyond the worked-out colours.
20. As a Theme author, I want `neno config check` to warn when my explicit chrome colours fall below readable contrast, so that I notice before users do.

### My own Themes

21. As a user, I want to add my own Theme files to a themes folder next to the config file, so that I can use any Theme.
22. As a user, I want Ghostty theme files to work unchanged in that folder, so that I can use any of the roughly 1,300 community Themes, or a project's Ghostty port, without converting it.
23. As a user, I want a Theme file with the same name as a bundled Theme to replace it, so that I can adjust a bundled Theme.
24. As a user editing a Theme, I want neno to apply a saved Theme file straight away, so that I can see the result as I work.
25. As a user, I want `neno config check` to validate my Theme files and report errors with line numbers, so that a typo doesn't silently break my colours.
26. As a user, I want a broken Theme file reported in the window while the last good colours stay in place, so that a mistake never leaves me with an unreadable window.
27. As a user who prefers agents, I want the configuration skill to teach my coding agent to write Theme files and set Themes per Host, so that I can say "make prod red" and have it done correctly.
28. As a coding agent, I want `neno config schema` to describe the TOML Theme format, so that I can write Themes without guessing.

### Independence from the desktop

29. As a user, I want my Theme to stay the same when my desktop switches between light and dark, so that neno always looks exactly as I chose.

### Switching while working

30. As a user, I want a Theme change to repaint every open Tab in the window at once, scrollback included, without reconnecting or reattaching, so that switching is instant.
31. As a user previewing Themes, I want the preview to stay local to my window until I keep a Theme, so that programs in my Sessions aren't told about Themes I'm only browsing.

### What programs see

32. As a vim or neovim user, I want programs that ask for the terminal's colours to get my Theme's colours, so that they pick matching colours.
33. As a user, I want programs that ask whether the terminal is light or dark to get my Theme's answer, not my desktop's, so that a dark Theme on a light desktop still gets dark colours in vim.
34. As a neovim user, I want programs that asked to be told about colour changes to be notified when I switch Theme, so that they adapt without restarting.
35. As a user, I want programs in a detached Session to keep getting answers from the last Theme sent, so that they never hang and never get made-up colours.
36. As a user with base16-shell or pywal in my rc files, I want colours that a program set itself to survive a Theme switch, so that my shell's colour setup isn't undone.
37. As a user, I want a Recovered Session to start with the Theme's own colours, so that colours set by a program that died with the old shell don't linger.

### Two computers

38. As a user on two computers with different Themes, I want each computer to draw a shared Session in its own Theme, so that each screen looks the way I set it up there.
39. As a user, I want programs to get the colours of the computer that holds Control, and to be told when Control moves to a computer with a different Theme, so that programs fit the screen I'm typing on.

### Bold text

40. As a user, I want bold text to keep its colour by default, with a setting that brightens bold text in the first eight terminal colours, so that both conventions are available.

## Implementation Decisions

### What a Theme is

- **Contents.** A Theme holds:
  - a name
  - background, foreground and cursor colours, plus an optional cursor-text colour
  - terminal colours for any of the 256 indexes, usually the first 16; unset indexes keep the standard xterm values
  - selection background and foreground
  - an optional light or dark value
  - in TOML Themes only, optional chrome colours
- **Colours only.** A Theme has no fonts, no transparency, no blur and no background image.
- **Light or dark.** A Theme without an explicit value is light when its background's relative luminance is above 0.5, and dark otherwise, the same rule Ghostty uses. The value only answers programs' light/dark questions (ADR 0006).

### Catalogue (ADR 0015)

- **What's bundled.** About 40 Themes in 11 families:
  - Dracula and Alucard
  - Tokyo Night: Night, Storm, Moon, Day
  - Rosé Pine: main, Moon, Dawn
  - Catppuccin: Latte, Frappé, Macchiato, Mocha
  - Gruvbox and Everforest: dark and light, each hard, medium and soft
  - Kanagawa: Wave, Dragon, Lotus
  - One Dark and One Light
  - GitHub: Light, Dark, Dark Dimmed, High Contrast and Colorblind variants
  - Solarized dark and light
  - Nord: dark only
- **Where the colours come from.** Each Theme is generated at build time from a pinned commit of its family's official source. Tokyo Night comes from the MIT VS Code original. The build records each Theme's source URL, commit and licence, and that record feeds neno's licence notices. Bundled Themes are embedded in the Client binary.
- **Default.** Tokyo Night.

### File formats and lookup

- **Themes folder.** User Themes live in a themes folder next to the config file.
  - A file ending in `.toml` is a neno Theme, named after the file without the extension.
  - Any other file is read as a Ghostty theme file, named after the whole file name, as Ghostty names them.
  - Names compare case-insensitively.
  - A user Theme replaces a bundled Theme with the same name.
- **neno's TOML format.** It holds the Theme contents above. An optional chrome table names chrome colours explicitly, and an optional field states light or dark. Its JSON Schema is part of what `neno config schema` prints.
- **Ghostty format.** neno reads Ghostty's line format unchanged: `palette = N=#rrggbb`, `background`, `foreground`, `cursor-color`, `cursor-text`, `selection-background` and `selection-foreground`. Other keys are ignored, and `neno config check` lists them as warnings. Chrome colours are always worked out, and light or dark always comes from background brightness.
- **Config settings.**
  - A top-level `theme` setting names the default Theme.
  - Each Host entry may carry its own `theme`.
  - A bold-brightening setting, off by default, makes bold text in terminal colours 0–7 use colours 8–15.
- **Reloading.** The themes folder is watched like the config file. A saved file is reloaded and applied. If a file is invalid, the last good Theme stays in effect and the window shows the error. `neno config check` reports the same error with a line number.

### Writing the choice

- **Where the picker writes.** Keeping a Theme in the picker writes the `theme` setting into the config file, either at the top level or in the current Host's entry. The edit keeps the file's existing comments and formatting, using the same edit path as the "Add host" form (ADR 0013).
- **Hosts that are only an alias.** If the Host exists only as a `~/.ssh/config` alias, the picker adds a Host entry holding only the alias and the Theme. neno never writes to `~/.ssh/config`.
- **Applying the change.** Writing the file triggers the normal reload path, which is how other windows pick up a new default Theme.

### Chrome colours (ADR 0015)

- **Worked out from the Theme:**
  - the active Tab uses the terminal background
  - the tab strip and title bar use the background shifted slightly toward the foreground
  - chrome text uses the foreground
  - Alert markers use the Theme's yellow, and the read-only Control bar uses its blue
  - list selection in dialogs and the command palette uses the selection colours
- **Contrast.** Worked-out text colours are adjusted in lightness until they reach at least 4.5:1 contrast (WCAG) against their background.
- **Explicit colours.** Chrome colours stated in a TOML Theme are used exactly as given. `neno config check` warns when they fall below 4.5:1.
- **Title bar.** neno draws its own title bar on GNOME in the Theme's colours, and winit's built-in GNOME title bar (the `wayland-csd-adwaita` feature) is turned off. neno never reads the desktop's appearance setting.

### Rendering in the Client

- **Applying a Theme.** The Theme's colours become the default colours of each libghostty-vt replica in the window, set through libghostty-vt's default-colour options.
- **What the renderer reads.** The render state hands out resolved colours with program changes already applied. The renderer applies bold brightening itself, because libghostty-vt doesn't.
- **Switching.** A Theme switch, whether a preview or a kept choice, updates the defaults of every replica in the window and redraws every row, scrollback included.
- **Previewing.** A preview changes only the local window. Workers are told only when a Theme is kept, and Esc restores the previous defaults.

### Worker colours and program queries (ADR 0006)

- **What the Client sends.** The presentation facts the Client in Control sends include the Theme's background, foreground and cursor colours, all 256 terminal colours, and the light/dark value. The Client sends them when it attaches, when a kept Theme changes, and when Control moves to it. This is part of the bridge protocol from the first `neno-server` Release.
- **Defaults always set.** The worker sets these as its libghostty-vt default colours and always has a background and foreground set. libghostty-vt doesn't answer colour queries while they are unset. The last facts received are stored in the Session's metadata, so answers survive while no Client is attached.
- **Answering queries.** libghostty-vt answers colour queries itself (OSC 4, 10, 11 and 12) from the effective colours, through the worker's PTY. The worker answers light/dark queries (`CSI ? 996 n`) through libghostty-vt's colour-scheme callback, using the stored light/dark value.
- **Change notifications.** When the stored colours change and a program has turned on colour-scheme notifications (mode 2031), the worker writes the colour-scheme report (`CSI ? 997 ; 1 n` for dark, `CSI ? 997 ; 2 n` for light) to the PTY. It sends it on every change, even when the light/dark value is the same, because programs re-read colours when they receive it.
- **Colours a program set.** libghostty-vt keeps program-set colours (OSC 4, 10, 11 and 12, and Kitty's OSC 21) in a layer separate from the defaults, so a Theme switch leaves them in place. Both the worker and the Client's replica see the same program output, so both keep the same changes.
- **Recovery.** Recovering a Session clears all program-set colours, alongside the existing reset of alternate-screen and input modes, before the new shell starts.

## Testing Decisions

- **What a good test is.** As in the MVP spec: test behaviour through a public seam and assert what a user or a program in a Session would observe, never internal structure.
- **Seam 1: the Client core against real `neno-server` in containers.** A small test program runs inside a Session. It sends colour queries (OSC 4, 10, 11, 12) and light/dark queries (`CSI ? 996 n`), can turn on mode 2031, can set colours itself, and records every byte it receives. Scenarios:
  - replies match the Theme of the Client in Control
  - replies in a detached Session match the last Theme sent
  - keeping a new Theme produces a colour-scheme report and new replies, while previewing produces neither
  - two test Clients with different Themes: moving Control produces a report and switches the replies
  - colours the test program set survive a Theme switch
  - after a simulated reboot and Recovery, replies return the Theme's colours instead of the program's
- **Seam 2, widened: the Client above the platform layer.** Driven by synthetic key and text events, and checked through rendered frames (golden images), the config file on disk and Sessions on the container Hosts. Scenarios:
  - open the palette, choose "Theme…", move through the list: each frame shows the previewed Theme
  - Esc restores a frame identical to the one before
  - Enter writes the setting with the file's comments intact, both for all Hosts and for this Host
  - an alias-only Host gets a minimal entry
  - a Theme switch repaints every Tab, scrollback included
  - golden images for Tokyo Night, a light Theme (Catppuccin Latte), a TOML Theme with explicit chrome, a Ghostty theme file, a deliberately low-contrast Theme whose chrome text gets adjusted, and bold brightening on and off
- **Seam 3: the `neno config check` CLI.** Valid and invalid TOML Themes, with line numbers on errors. Ghostty files with unknown keys produce warnings. A user Theme overrides a bundled Theme by name, and explicit chrome colours below the contrast limit produce warnings.
- **CI checks:**
  - every bundled Theme has a recorded source, commit and licence, and appears in the licence notices
  - every bundled Theme's worked-out chrome passes the contrast rule
  - the configuration skill's Theme examples pass `neno config check`
- **Prior art.** neno has no tests yet; these scenarios join the MVP spec's Seam 1 and Seam 2 harnesses. Ghostty's colour-handling tests in libghostty-vt are a reference for the exact reply formats.

## Out of Scope

- Following the desktop's light or dark mode, and light/dark Theme pairs (ADR 0015).
- Background transparency, blur and background images.
- Bundling the whole iTerm2-Color-Schemes collection; any of its Ghostty files can be dropped into the themes folder instead.
- Fonts in Themes. Font family and size stay separate settings.
- Theme formats other than neno's TOML and Ghostty's, such as iTerm2 `.itermcolors`, base16 YAML, Alacritty, Kitty or WezTerm schemes.
- Themes per Tab or per Session. Themes are set for all Hosts or per Host.
- A Theme editor, and a settings screen (ADR 0013).
- Taking the desktop's accent colour.

## Further Notes

- **Milestone.** Themes ship in milestone 3 (GUI), together with the command palette that hosts the picker.
- **libghostty-vt facts this design relies on** (checked against `vt-1.1.0`):
  - default colours can be changed at any time
  - program-set colours live in a separate layer and survive changes to the defaults
  - colour queries get no reply while the default background and foreground are unset
  - light/dark queries go through an embedder callback
  - mode 2031 is tracked, but the embedder must send the reports itself
  - the render state hands out resolved colours, without bold brightening
- **Assumption made while writing this spec:** bold text keeps its colour by default (story 40). This wasn't settled in the grilling.
