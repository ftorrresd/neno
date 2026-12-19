# neno MVP: persistent remote terminal sessions

Status: resolved

> Your terminal. Anywhere. Always there.

This spec replaces the earlier "Moorline" product specification. It uses the vocabulary in GLOSSARY.md and follows ADRs 0001–0017.

## Problem Statement

I do most of my work on remote Linux machines, and more and more of it runs through coding agents such as Claude Code and Codex on those machines. My terminal is the weak link:

- **Losing the connection loses the work.** When my laptop sleeps, the Wi-Fi drops or I close the terminal, my remote shells die, or I have to remember to run everything inside tmux or screen. Those tools add a second layer of key bindings, scrollback and copy mode that fights my terminal.
- **A reboot erases everything.** When a remote machine reboots, my working directories, command history and the output I was reading are gone.
- **Agents can't see my files or screenshots.** A coding agent running on a remote host can't read a screenshot on my clipboard or a file on my desktop. I end up copying files over by hand and typing paths.
- **Hosts are locked down.** The machines I work on often have no root access, no internet access and old distributions (RHEL 8, Ubuntu 20.04, sometimes CentOS 7). I can't install a server-side helper through a package manager, and I can't open ports.
- **Each host is a separate chore.** I juggle several hosts at once, each with its own pile of terminal windows and no memory of what was open.

## Solution

neno is a Linux desktop terminal (Windows later) whose shells live on remote Hosts.

- **No setup on the Host.** I add a Host and neno connects over SSH with its own built-in SSH client. On first connect it installs its own unprivileged `neno-server` into my home directory: no root, no internet access on the Host, no package manager.
- **Sessions outlive the Client.** Every shell is a Session that keeps running on the Host when I close a Tab, quit neno, lose the network or switch computers. neno reconnects by itself and brings the screen back exactly as it was.
- **Reboots are survivable.** When the Host reboots, my Sessions become Interrupted. The next time I attach one, neno Recovers it: a fresh shell in the same working directory, with the old screen, scrollback and command history in place.
- **One window per Host.** Each Host has one window (its Connection) with as many Tabs as I like. Each Tab shows one Session and can carry a name. neno remembers which Host windows and Tabs were open.
- **Files go where the agent can read them.** I drop a file or paste a screenshot into a Tab. neno copies it to that Host and types the remote path into the Session, so my coding agent can read it. Shift+drop and `neno get` move files in either direction.
- **Alerts when I'm not looking.** When an agent in a background Tab or a detached Session needs me, neno shows it.
- **Installing a newer neno is safe.** A newer Client works with the older `neno-server` already on a Host and asks before Updating it. Updating never disturbs running Sessions.
- **Configuration is a file.** neno's settings and Hosts live in a hand-editable TOML file, and neno ships an agent skill so my coding agent can edit it for me.

## User Stories

### Hosts and connecting

1. As a neno user, I want a host picker when neno has nothing to restore, so that my first action is choosing or adding a Host.
2. As a neno user, I want an "Add host" form with address, port, user and authentication method, so that I can connect without editing a file.
3. As an OpenSSH user, I want any alias from my `~/.ssh/config` to be usable as a Host, so that I don't repeat settings I already maintain.
4. As an OpenSSH user, I want neno to read my `~/.ssh/config` fresh on every connect, including `Include` and `Match host/user` blocks, so that my edits apply immediately.
5. As an OpenSSH user, I want neno to honour `HostName`, `User`, `Port`, `IdentityFile`, `IdentitiesOnly` and `UserKnownHostsFile`, so that connections behave as they do with `ssh`.
6. As an OpenSSH user, I want a visible warning when my config uses a directive neno doesn't support (such as `ControlMaster`, GSSAPI, `ProxyJump` or `ProxyCommand`), so that nothing is silently ignored.
7. As a user, I want to log in with a password, so that I can use hosts without keys.
8. As a user on a host with MFA, I want keyboard-interactive prompts with several rounds, so that one-time codes and challenge questions work.
9. As a key-based user, I want OpenSSH, PKCS#8 and PuTTY private keys, encrypted or not, so that my existing keys work.
10. As a user of ssh-agent, I want neno to sign with my agent's keys, so that I never type key passphrases into neno.
11. As an enterprise user, I want OpenSSH user certificates to work, both from a key file and through my agent, so that certificate-based logins work.
12. As a security-conscious user, I want neno never to forward my SSH agent unless I ask, so that remote hosts can't use my keys.
13. As a user meeting a new Host, I want to see its key fingerprint and accept it explicitly, so that I'm not exposed to a man-in-the-middle attack.
14. As a security-conscious user, I want a changed host key to block the connection until I explicitly trust the new key, so that a substituted key can't slip through.
15. As a security-conscious user, I want `@revoked` entries in my known_hosts honoured, so that revoked host keys are refused.
16. As an OpenSSH user, I want neno to read my `~/.ssh/known_hosts` but write new keys only to its own file, so that my OpenSSH files are never modified.
17. As a user whose OpenSSH known_hosts holds an outdated key, I want neno to tell me to run `ssh-keygen -R <host>`, so that I know how to fix it.
18. As a user with a flaky network, I want a dropped Connection to reconnect automatically with backoff, so that I don't have to do anything.
19. As a password user, I want neno to keep my password in memory for as long as the Client runs, so that reconnecting doesn't ask again.
20. As a security-conscious user, I want passwords never written to disk, logs or command lines, so that they can't leak.
21. As an MFA user, I want a fresh prompt when a reconnect needs a new one-time code, so that reconnecting still works.
22. As a user connected to several Hosts, I want a failure on one Host to leave the others untouched, so that one bad network path doesn't freeze my work.
23. As a user, I want each window to show its Connection state (connecting, authenticating, installing, connected, reconnecting, needs authentication, failed), so that I always know what's happening.
24. As a user, I want typing disabled while a Connection is down, so that keystrokes never disappear or arrive late.

### Installing and updating neno-server

25. As a user on a locked-down host, I want neno to install `neno-server` into my home directory with no root, sudo or package manager, so that I can use any host I can log in to.
26. As a user on a host with no internet access, I want the server binary to come from inside the neno Client, so that the Host never downloads anything.
27. As a user, I want installation to be automatic and idempotent, so that connecting twice, or from two computers at once, converges on one correct install.
28. As a user, I want neno to verify the uploaded server's size and SHA-256 before activating it, so that a corrupted upload is never used.
29. As a user on a host where SFTP is disabled, I want neno to work anyway, so that hardened hosts are still usable.
30. As a user on an older distribution (RHEL 8, Ubuntu 20.04, Debian 11, and CentOS 7 on a best-effort basis), I want `neno-server` to run, so that old hosts aren't excluded.
31. As a user whose home is mounted noexec, read-only or full, I want a specific error explaining the problem, so that I know what to fix.
32. As a user whose login scripts print text, I want neno to detect it and explain clearly, so that I'm not left with a mysterious protocol failure.
33. As a user on a host whose PAM or logind policy kills my processes at logout, I want neno to diagnose and report it, so that I understand why Sessions don't survive.
34. As a user who installed a newer neno, I want the new Client to keep working with the older `neno-server` on my Hosts, so that a new Client never strands my Sessions.
35. As a user who installed a newer neno, I want to be asked once per Host whether to Update its `neno-server`, so that I decide when the Host changes.
36. As a user who Updates a Host, I want my running Sessions to keep running on their old Release while new Sessions start on the new one, so that Updating interrupts nothing.
37. As a user with a Session on an older Release, I want a "Move to <new release>" action, so that I can bring it onto the new Release when I choose, knowing it ends the programs running in it.
38. As a user who declined an Update, I want everything on that Host, new Sessions included, to stay on its current Release, with a "don't ask again for this Host" option and an "Update neno-server" command in the palette, so that I stay in control.
39. As a user whose Host's server is older than my Client supports, I want a clear "Update required" message with older Sessions listed but not attachable, so that I understand why.
40. As a user who still runs an older Client somewhere, I want it to keep using its own Release on a Host where a newer one exists, and to label newer Sessions "needs neno X or newer", so that mixed versions don't break each other.
41. As a user, I want neno to delete old Releases from a Host once no Session uses them, so that my home directory doesn't fill up.

### Windows, Tabs and the Workspace

42. As a user, I want exactly one window per Host, so that each Host's Sessions are in one place.
43. As a user, I want opening a Host that's already open, from the picker or with `neno --connect <host>`, to focus its window, so that I never get duplicates.
44. As a user, I want many Tabs per window, each showing one Session, so that I can keep several shells per Host.
45. As a user, I want to name a Session by double-clicking its Tab or from the palette, so that I can tell my Tabs apart.
46. As a user on two computers, I want a Session's name stored on the Host, so that both computers show the same name.
47. As a user, I want an unnamed Tab to show the terminal title set by the shell or program, so that it's still meaningful.
48. As a user, I want closing a Tab or window to Detach, never kill, so that closing things is always safe.
49. As a user, I want the new-tab menu to list the Host's detached and Interrupted Sessions above "New session", so that I can re-attach them.
50. As a user, I want neno to restore my Workspace (which Host windows were open and which Sessions their Tabs showed) when it starts, so that I continue where I left off.
51. As a keyboard-driven user, I want shortcuts for new Tab, close Tab, next and previous Tab, host picker, copy, paste and command palette, so that I rarely need the mouse.
52. As a keyboard-driven user, I want every shortcut to be configurable and none to steal ordinary terminal keys, so that programs inside the terminal get the keys they expect.
53. As a user, I want a command palette for every neno action, so that I can find features without menus.
54. As a user on GNOME, I want a proper title bar with the Tabs in it, plus move, resize and window-menu behaviour, so that neno feels native without server-side decorations.
55. As a user, I want one neno process to hold all my windows, so that two windows never cost two logins.

### Session lifecycle and Control

56. As a user, I want my Sessions to keep running when I quit neno, close my laptop or lose the network, so that long jobs and agents keep working.
57. As a user, I want re-attaching to show the screen and scrollback exactly as they are now, so that I can pick up where I left off.
58. As a user who moves from desktop to laptop, I want attaching from the laptop to take Control automatically, so that I can type immediately.
59. As a user whose other computer took Control, I want my Tab to become read-only with a "Controlled from <computer> — Take back" bar, so that I know why I can't type and can reclaim it.
60. As a user, I want the Session's size to follow whichever Client holds Control, so that programs lay out for the screen I'm using.
61. As a user, I want a separate "Terminate session" action, with a confirmation when a program is still running, so that ending a shell is always deliberate.
62. As a user, I want a Session's Tab to close when its shell exits, and its saved state to be deleted, so that ended shells don't linger.
63. As a user, I want detached Sessions never to be cleaned up automatically, so that a long job is never killed behind my back.
64. As a user, I want a worker crash to affect only its own Session, so that one failure doesn't take down the rest.

### Recovery after a Host reboot

65. As a user whose Host rebooted, I want my Sessions to appear as Interrupted the next time I connect, so that I know what happened.
66. As a user, I want an Interrupted Session to be Recovered when I attach it, with the Workspace's Tabs attaching immediately on launch, so that the Host isn't flooded with shells nobody looks at.
67. As a user, I want a Recovered Session to show its old screen and scrollback, start a fresh shell in the same working directory, and restore its command history, so that I'm back in context.
68. As a user, I want a clear banner saying the machine restarted, running programs were stopped and a new shell started, so that I'm never misled.
69. As a user, I want neno never to rerun commands or restart programs after a reboot, so that nothing unexpected executes.
70. As a user whose working directory vanished, I want the shell to start in my home directory with a warning, so that recovery still works.
71. As a user, I want a damaged snapshot to fall back to whatever history and metadata survived, so that one corrupt file doesn't lose a Session completely.
72. As a user connecting from two computers right after a reboot, I want only one fresh shell per Session, so that recovery never duplicates shells.
73. As a user whose home directory is shared between machines (for example over NFS), I want each machine's Sessions kept separately, so that one machine never Recovers another's Sessions.
74. As a user whose Host was Updated before rebooting, I want Interrupted Sessions to Recover onto the newest installed Release, so that a reboot brings them onto the new Release without a Move.

### Terminal fidelity

75. As a user, I want correct rendering of Unicode, including combining characters, wide characters and box drawing, so that every program looks right.
76. As a user of fancy prompts, I want Nerd Font glyphs and Powerline separators to work with no font installation, so that Starship, Powerlevel10k and Oh My Posh render correctly.
77. As a user, I want true colour, all ANSI styles, every underline style, reverse video and every cursor shape, so that modern programs look as their authors intended.
78. As a user, I want the Kitty keyboard protocol, application cursor and keypad modes, and mouse tracking, so that editors and TUIs get precise input.
79. As a user who types through an input method, or uses compose and dead keys, I want correct input on X11 and Wayland, so that I can type my language.
80. As a user with a HiDPI or fractionally scaled display, I want sharp text and a correctly aligned grid, so that neno looks crisp.
81. As a user, I want to choose the font family and size, and to use my own installed fonts, so that the terminal suits my eyes.
82. As a user, I want sessions to report `TERM=xterm-256color` with `COLORTERM=truecolor` by default, so that ssh, sudo and containers inside a Session never hit "unknown terminal".
83. As a user who wants Ghostty's terminfo, I want an opt-in per Host, so that I can trade portability for accuracy.
84. As a user, I want programs started in a detached Session to get answers to their terminal queries, so that they never hang waiting for a Client.
85. As a user, I want programs to see my Theme's colours, and whether it is light or dark, when they query the terminal, so that they pick matching colours.
86. As a user, I want the full scrollback (20,000 lines by default, configurable), so that long output stays readable.

### Clipboard

87. As a user, I want to select text with the mouse and copy and paste with Ctrl+Shift+C and Ctrl+Shift+V, so that copying works as in other terminals.
88. As a user, I want pasted text sent as a bracketed paste when the program supports it, so that pasting into shells and editors is safe.
89. As a vim or neovim user, I want a yank inside a remote Session (OSC 52) to land on my local clipboard, so that copying out of remote editors works.
90. As a security-conscious user, I want to turn off remote clipboard writes per Host, so that I can lock down untrusted hosts.
91. As a security-conscious user, I want remote programs never to read my local clipboard, so that secrets on my clipboard stay private.

### Drops for coding agents

92. As a coding-agent user, I want to drag a local file onto a Tab and have it copied to that Host with its remote absolute path typed into the Session, so that my agent can read it.
93. As a coding-agent user, I want Ctrl+Shift+V with only an image on my clipboard to save that image to the Host and type its path, so that I can hand screenshots to a remote agent.
94. As a vim user, I want Ctrl+V never intercepted, so that visual-block mode keeps working even when a screenshot is on my clipboard.
95. As a user, I want the typed path followed by a space and never by Enter, so that nothing runs without my say-so.
96. As a user, I want the path quoted only when it needs to be, and inserted as a bracketed paste when the program supports it, so that shells and agents both accept it.
97. As a user, I want a Drop to land in the Session I dropped it on, even if I switch Tabs while it is being copied, so that files never end up in the wrong place.
98. As a user whose target Session ended or was Recovered while its Drop was being copied, I want neno to show the finished remote path instead of typing it, so that nothing goes into the wrong shell.
99. As a user dropping several files at once, I want each one copied separately, succeeding or failing on its own, so that one bad file doesn't spoil the rest.
100. As a user, I want neno to ask before Dropping a directory or a very large file, so that I don't flood the Host by accident.
101. As a user, I want Drops stored privately on the Host and deleted when their Session Ends, or after seven days the next time a Client connects, so that they don't pile up.

### Transfers

102. As a user, I want Shift+drop to copy a file into the Session's current directory instead, so that I can put files where I'm working.
103. As a user, I want to run `neno get <file>` inside a Session to download that file to my computer's Downloads folder, so that I can grab results without leaving the terminal.
104. As a user, I want "Upload…" and "Download…" in the palette, where I can type a remote path, so that I have an alternative to dragging.
105. As a user, I want to see Transfer progress and be able to cancel, so that I stay in control of big copies.
106. As a user, I want interrupted Transfers to resume and every file verified by SHA-256, so that big files arrive intact.
107. As a user, I want neno never to overwrite an existing file without asking, so that I don't lose data.
108. As a user, I want typing to stay responsive during a big Transfer, so that bulk data never delays my keystrokes.

### Alerts

109. As a coding-agent user, I want a background Tab to show a marker, and my desktop to show a notification, when its Session rings the bell or sends a notification sequence, so that I know my agent needs me.
110. As a user, I want no extra Alert for the Tab I'm looking at, so that neno doesn't nag me.
111. As a coding-agent user, I want a detached Session that raised an Alert to be marked in the new-tab menu, so that I see it the next time I open that Host's window.

### Shell integration and history

112. As a bash or zsh user, I want neno's shell integration injected without editing my rc files, so that my dotfiles stay mine.
113. As a user, I want each Session to start my login shell from a clean environment, so that it behaves like `ssh host` and never holds stale SSH variables.
114. As a user, I want every command recorded both in the Session's own history and in my normal history file, respecting `HISTCONTROL` and `HISTIGNORE`, so that history works inside and outside neno.
115. As a user, I want a Session's own history file deleted when the Session Ends, so that history doesn't accumulate.

### Configuration

116. As a user, I want my Hosts and settings in one hand-editable TOML file that neno reloads when I save it, so that configuration is transparent.
117. As a user, I want a palette command that shows where the settings file is, so that I can find it.
118. As a user, I want `neno config check` to validate the file and report errors with line numbers, so that typos are caught.
119. As a user who prefers agents, I want `neno skill install` to install a skill that teaches my coding agent to edit neno's configuration, so that I can say "add host dev" and have it done right.
120. As a coding agent on the user's desktop, I want `neno config path`, `neno config check` and `neno config schema`, so that I can edit the file without guessing its format.

### Platform, distribution and footprint

121. As an AlmaLinux 9 desktop user, I want neno to run under both X11 and Wayland, so that it works on my desktop as shipped.
122. As a user, I want the Client to be a single executable that needs nothing beyond glibc and the desktop's own display libraries, so that it runs without installing packages.
123. As a user, I want `neno --version` and `neno --doctor` to work without a display, so that I can diagnose problems over SSH.
124. As a user, I want neno to start in at most 300 ms and use at most 80 MiB of memory with one small terminal, so that it feels light.
125. As a user, I want idle Sessions and an idle Client to use essentially no CPU, so that my battery lasts.
126. As a user, I want attaching to a small live Session on a LAN to take at most 500 ms after authentication, so that switching feels instant.
127. As a user, I want no telemetry, no accounts and no cloud service, so that my work stays on my machines.
128. As a user, I want license notices available from the binary, so that redistribution obligations are met.

## Implementation Decisions

### Shape of the system

- **Two executables.** The Client, `neno`, is a dynamic glibc 2.34 binary for x86-64. `neno-server` is a single fully static musl binary with a faster allocator than musl's default (ADR 0002). The Client embeds the compressed `neno-server` for its own Release together with a release manifest.
- **No session daemon on the Host** (ADR 0001). Each Session is an independent worker process. A bridge is started per Connection over a non-PTY SSH exec channel. It finds workers through their sockets and on-disk session records, connects to them directly, and runs reboot recovery itself while holding a lock.
- **`neno-server` subcommands:** `version`, `doctor`, `bridge --stdio`, `worker`, `transfer`, `session list`, `session terminate`, the shell-integration helper, and an export command that lets a newer Release read an older Release's saved screen as plain terminal output. The `daemon` subcommand from the earlier spec is gone.
- **The remote server is authoritative.** Workers own the PTY, the login shell, a headless libghostty-vt terminal, event ordering, the replay buffer, snapshots and the journal. The Client keeps a libghostty-vt replica of each attached Session for rendering.
- **The session worker is Rust on libghostty-vt's C API,** linked statically from a pinned `vt-1.x` release tag built with Zig 0.17.x. zmx is reference code only (ADR 0012).

### Session worker

- **Starting a worker.** The worker is spawned detached (`setsid`), with inherited SSH descriptors closed and standard streams redirected. It is spawned before any multithreaded runtime starts in that process. Process identity is checked with the boot ID plus the PID's start time.
- **Starting the shell.** The shell is `$SHELL`, started as a login shell from a scrubbed environment: `HOME`, `USER`, `LOGNAME`, `SHELL`, a default `PATH`, `TERM=xterm-256color`, `COLORTERM=truecolor`, an initial `LANG=C.UTF-8`, and `NENO_*` variables. The Client's locale is not forwarded.
- **libghostty-vt setup.** Scrollback limits are set explicitly, because the library default is about one page. Parser continuation tracking is enabled before any PTY bytes are fed in, so snapshots can be taken mid-sequence.
- **Terminal queries** are answered by the worker (ADR 0006), using presentation facts that the Client in Control sends when it attaches and whenever they change: the Theme's colours, cell pixel size, and the Theme's light/dark value. The `themes` spec details this. While no Client is attached, the last values are used. The Client's replica never answers.
- **OSC 52.** Clipboard writes are forwarded to the Client in Control, which applies them unless they're turned off for that Host. Clipboard reads are refused.
- **Control.** Exactly one attached Client holds Control, and the most recent attach takes it. Other attached Clients are read-only. Input and resize are accepted only from the holder.
- **Alerts.** The bell and desktop-notification sequences (OSC 9 and OSC 777) become Alert events. While no Client is attached, the worker remembers that an Alert happened.
- **Lifecycle states:** Creating, Running, Interrupted, Recovering, Ended. A Running Session with no Client attached is detached, not Ended. When a Session Ends, its saved state is deleted; there is no archive.

### Persistence and recovery

- **Per-machine state.** State lives in a per-machine directory keyed by `/etc/machine-id`, falling back to the hostname, under the XDG state and cache homes (ADR 0005). Release binaries live under the XDG data home and are shared between machines. Runtime sockets live under `XDG_RUNTIME_DIR`, with a short, private fallback when it is unset. Directories are 0700, files 0600, executables 0700.
- **No database on the Host.** Each Session has its own directory holding a metadata file, a snapshot, a journal and a history file. Only that Session's worker writes them, and it replaces them atomically.
- **Snapshots and journal.** A libghostty-vt snapshot is written every 30 seconds while the screen has changed; idle Sessions write nothing. Between snapshots, a journal records the raw PTY output, resizes and other state changes in order, with a generation and sequence number on every record. The journal is synced every second. Writes go to a temporary file, then fsync, rename and a directory sync. An old snapshot and the journal it covers are retired only after the new snapshot has been committed.
- **Defaults** (all configurable): scrollback 20,000 lines, replay buffer 4 MiB per Session, 100 MiB of storage per Session, 2 GiB in total. Memory limits include decoded images and pending frames. Each worker enforces its own Session's quota. The bridge checks the total when a Client connects, since there is no daemon to do it (ADR 0001).
- **Recovering an Interrupted Session.** Recovery happens when something attaches to the Session, under a per-Session lock. It loads the last valid snapshot, replays the valid part of the journal with side effects turned off, resets stale alternate-screen and input modes, increments the generation, starts a fresh login shell in the saved working directory, restores the Session's history and prints the recovery banner.
  - If the working directory is gone, the shell starts in the home directory with a warning.
  - If the snapshot was written by a different Release, that Release's own binary exports the main screen and scrollback as plain terminal output, and recovery starts from that. If the old binary is gone, it falls back to plain text.
- **No environment variables are restored** (ADR 0011). Programs are never restarted and commands are never replayed.

### Shell integration

- **Bash first, then zsh, both written from scratch** (ADR 0007). Bash starts with `--posix` and `ENV` pointing at neno's script, which then emulates the normal login or interactive startup files. Zsh starts with a temporary `ZDOTDIR` that hands off to the user's real `ZDOTDIR`. Neither edits the user's rc files.
- **What it reports to the worker,** at each prompt and over private IPC: prompt boundaries, the working directory and the exit status. It is cheap enough to run on every prompt.
- **History.** Each command is appended to the Session's own history file and to the user's normal history file, respecting `HISTCONTROL` and `HISTIGNORE`. The Session's own file is deleted when the Session Ends.
- **The `neno` command.** The integration defines a `neno` shell command inside Sessions, which provides `neno get`. `PATH` is not modified.

### Bridge protocol and synchronisation

- **Framing.** Length-prefixed Protobuf messages in a versioned envelope, with a documented big-endian length prefix and a maximum frame size of 1 MiB. Snapshots are sent in chunks and decompressed within strict bounds. Every message has request correlation, numeric structured error codes, capability flags, timeouts and cancellation. stdout carries only frames; diagnostics go to stderr.
- **Operations:** hello (with Release identity and capabilities), list and create Sessions, attach and detach, terminate, terminal input and output, resize, presentation facts, snapshot begin/chunk/end, acknowledgements, Session changed and ended, Alerts, clipboard writes, ping and pong, error.
- **Compatibility** (ADR 0009):
  - Each Client release declares the oldest `neno-server` Release it supports.
  - Within that range, protocol changes only add things, and the Client enables features from the capabilities the server announces.
  - Each Session is served by the bridge of its own Release, so one Connection may run several bridges.
  - The plain-terminal-output sync path ships in the very first `neno-server` Release.
- **Sync on attach.**
  - The Client presents the Session, the generation and the last sequence it has.
  - If the generation matches and the missed range is still buffered, the server replays it.
  - Otherwise it sends a snapshot when both sides use the same snapshot format, or plain terminal output when they don't, followed by every event after that point. Snapshot and subscription share one atomic ordering boundary.
  - Plain terminal output loses whatever sits behind a full-screen program open at attach time, and inline images. Live output after that point is exact.
  - Catch-up queues are bounded. A Client that falls too far behind is re-synced or detached with an explicit error. The PTY is never blocked by a slow Client.
- **Input.** Each input carries a Client ID, a token proving that Client holds Control, the generation and a monotonic input ID. The live worker drops duplicates. Input whose delivery is uncertain is never replayed after a worker crash or a generation change.

### Installing and updating

- **Probing the Host.** The installer runs a minimal shell probe to find the architecture and a user-writable install location. It handles unsupported platforms, noexec and read-only homes, a full disk, permission errors, stale locks and concurrent installs, each with a specific error message.
- **Uploading.** The binary is streamed over an SSH exec channel into a private, uniquely named staging directory. The installer checks the size, then runs the staged binary once to report its own SHA-256, compares it with the expected value, and activates the Release atomically next to existing Releases. No SFTP is involved (ADR 0004).
- **Noisy login scripts** are detected before the bridge starts, and neno fails with an explanation.
- **The Update prompt** follows ADR 0009: asked once per Host per Client release, "don't ask again for this Host", an "Update neno-server" palette command, a Move action on older Sessions, and Interrupted Sessions Recovering onto the newest installed Release. Declining keeps everything on that Host, new Sessions included, on the old Release. A Release is deleted once no Session uses it.

### Client core (headless library, also the main test seam)

- **One connection state machine per Host,** with the states disconnected, connecting, authenticating, installing, connected, reconnecting, authentication-required and failed. It uses bounded queues, exponential backoff with jitter, cancellation and heartbeats. One SSH transport per Host carries separate channels for control, terminal streams and Transfers.
- **SSH** uses russh with a statically linked crypto backend and no OpenSSL. Supported authentication: password, keyboard-interactive with several rounds, OpenSSH, PKCS#8 and PuTTY keys (encrypted or not), ssh-agent, and OpenSSH user certificates. Passwords are kept in memory only, for the Client's lifetime. The agent is never forwarded by default.
- **Host-key checking is neno's own** (ADR 0008). It reads the OpenSSH known_hosts plus neno's own file, handles wildcard host patterns and tab-separated fields, enforces `@revoked`, and writes only to neno's own file.
- **ssh_config** is read on every connect with a full parser that handles `Include` and `Match host/user`. Unsupported directives that change how the connection is made produce warnings.
- **Each attached Session** has a libghostty-vt replica fed the same raw bytes as the worker. Rendering reads its render state.
- **Drops and Transfers** go through a queue on their own channel (`neno-server transfer`) with SHA-256 verification, resume, atomic rename, quotas and private file modes.
  - Each Drop captures the Host, Session and generation at the moment of the drop. It types the path only if that Session is still attached, the generation is unchanged and the Client still holds Control.
  - Drops are stored per Session in the Host's per-machine cache directory. They are deleted when their Session Ends. Drops older than seven days are cleaned up when a Client connects, because nothing does cross-session housekeeping otherwise (ADR 0001).
- **Workspace and configuration** (ADR 0013):
  - The Workspace is a small state file, rewritten atomically.
  - Hosts and settings live in one TOML file, reloaded when it is saved, with a published JSON Schema.
  - There is no SQLite.
  - `neno config path|check|schema` and `neno skill install` are part of the CLI.
  - The configuration skill is a standard `SKILL.md`, embedded in the binary. `neno skill install` copies it into Claude Code's skills folder by default, and `--dir` puts it anywhere else. It serves agents on the user's desktop; an agent inside a remote Session cannot change the Client's configuration.
- **One process per desktop login.** `neno --connect <host>` and `--new-window` reach the running instance and open or focus that Host's window.

### GUI (ADR 0014)

- **Platform layer.** winit 0.31, pinned to an exact beta, wrapped in a thin platform module that holds all winit code. It provides windows, keyboard (physical keys, left/right modifiers, IME and compose), clipboard (text and images, including on GNOME Wayland), file drops, and client-side decorations on GNOME. neno draws its own title bar in the Theme's colours, and winit's built-in GNOME title bar is turned off (ADR 0015). On Windows, Print Screen-style clipboard bitmaps will need a small extra, later.
- **Rendering.** Drawn on the CPU through softbuffer into shared memory, with text from cosmic-text and swash and a glyph cache. The rasteriser for 2D shapes is not chosen yet (candidate: tiny-skia). Only changed rows are redrawn, frames are capped at the display refresh rate, hidden windows aren't drawn, and nothing redraws while idle. The grid geometry follows terminal cell-width rules rather than glyph advances.
- **Fonts.** A redistributable monospaced Nerd Font (candidate: JetBrains Mono Nerd Font Mono) is embedded, with its license audited. User fonts are found without the fontconfig library.
- **Our own widget kit.** Building blocks: text field with IME, buttons, lists, modal dialogs and a progress view. Screens built from them: tab strip (names, Alert markers, read-only state), client-side title bar, host picker with an "Add host" form, authentication, keyboard-interactive and host-key dialogs, command palette, Transfer progress view, Control bar, recovery and Update prompts. The MVP has no settings screen.
- **Default shortcuts:** Ctrl+Shift+T new Tab; Ctrl+Shift+W close Tab (Detach); Ctrl+Shift+N host picker; Ctrl+Shift+C and Ctrl+Shift+V copy and paste; Ctrl+Shift+P palette; Ctrl+PageUp and Ctrl+PageDown switch Tabs. All are configurable through the `[keys]` table, and no default takes a key that terminal programs rely on (ADR 0016). The earlier split and sidebar shortcuts are gone.
- **Desktop notifications** for Alerts speak the desktop's notification service over D-Bus natively, without a D-Bus library.

### Runtime dependency contract

- **The Linux Client** may load glibc, `libgcc_s`, and the display stack: the Wayland client libraries, libxkbcommon, the libxcb/libX11 family, libEGL/libGL and libvulkan. It should load them at runtime wherever possible (ADR 0010). Everything else is bundled. TLS and crypto libraries, SQLite, fontconfig, FreeType, `libstdc++`, GTK, Qt and D-Bus libraries are forbidden as runtime dependencies.
- **`neno-server`** is fully static.

### Performance budgets (acceptance targets, measured on a documented reference machine)

| Metric | Target |
|---|---:|
| Client cold start to first frame, no network | ≤ 300 ms |
| Client idle RSS, one small terminal | ≤ 80 MiB |
| Idle worker RSS, per Session | ≤ 10 MiB |
| Idle CPU, Client and workers | < 1% of one core |
| Stripped `neno-server` | ≤ 15 MiB |
| Stripped Client, including embedded server and fonts | ≤ 50 MiB |
| Local input-to-PTY overhead, p95, excluding network | ≤ 10 ms |
| Attach to a small live Session on a LAN, after authentication | ≤ 500 ms |

The earlier "session manager RSS" budget is gone along with the daemon. A failed budget is documented together with its measurements, never silently relaxed.

## Testing Decisions

- **What a good test is.** A good test exercises behaviour through a public seam and asserts what a user or a remote program would observe. That means bytes reaching the shell, the screen a Client shows, files on the Host, a prompt appearing. It doesn't assert internal structure, private functions or the order of calls. Tests should survive refactoring of everything behind the seam.
- **Seam 1, the main one: the Client core against real Hosts.** The headless Client library that the GUI drives is tested against real `neno-server` builds over real sshd. The Hosts are containers running AlmaLinux 8 and 9, Ubuntu 20.04 and 24.04, Debian 11, and CentOS 7 (best effort), using ordinary unprivileged accounts with no outbound internet. Scenarios cover:
  - **installation:** first install, idempotent and concurrent installs, interrupted uploads, noexec and full-disk homes, noisy login scripts
  - **SSH:** every authentication method, host-key acceptance, changed and revoked keys, ssh_config aliases with `Include` and `Match`
  - **Sessions:** create, attach, detach, Terminate, Ended, Control handover and read-only Clients, a slow Client never blocking the PTY, reconnecting after dropped links
  - **recovery:** Interrupted Sessions and recovery, including a damaged snapshot, a vanished working directory, shared home directories and concurrent recovery
  - **Drops and Transfers:** typing into the right Session, quoting, resume, integrity, no silent overwrite
  - **Alerts and queries:** Alerts while detached, terminal queries answered with no Client attached
  - **compatibility:** each Client against its oldest and newest supported `neno-server`, built from release tags, including the Update prompt, Move, and plain-terminal-output sync
  - **programs:** scripted runs of bash, zsh, vim, neovim, nano, less, htop, btop, tmux, fzf, lazygit, Claude Code and Codex where they can be installed in the container image. None of them is a runtime dependency.

  It needs one test-only hook inside `neno-server`: overriding the boot ID and machine ID it reads, so that reboots and shared home directories can be simulated. Restarting a container does not change the kernel's boot ID. Convergence between the worker and the Client's replica is checked with a semantic digest of terminal state, not by comparing snapshot bytes.
- **Seam 2: frame rendering to pixels.** We draw on the CPU, so a frame rendered from a given UI state and terminal state is deterministic. Golden-image tests cover fonts, Nerd Font glyphs, wide, combining and ambiguous-width characters, box drawing, styles and colours, cursor shapes, selection, HiDPI scale factors, and every widget-kit screen (Tabs with names and Alerts, dialogs, palette, Transfer view, Control bar). No display server is needed.
- **Seam 3: the platform layer.** The winit wrapper stays thin. Clipboard text and images, file drops, keyboard layouts, compose and IME get an automated smoke test under headless Weston and Xvfb. A manual release checklist covers real AlmaLinux 9 desktops (GNOME on Wayland and X11, plus KDE).
- **Fuzzing:** protocol frame decoding, snapshot and journal reading (including truncation and corruption), the configuration file parser, and terminal byte streams fed to the worker.
- **CI checks on release artifacts:**
  - an ELF audit: an allowlist of DT_NEEDED entries for the Client, no glibc symbol newer than 2.34, a fully static `neno-server`, and no instructions beyond the conservative x86-64 baseline
  - runtime tracing for any required dlopen
  - a check that the embedded server's hash matches the release manifest
  - performance benchmarks against the budgets
  - the configuration skill's examples run through `neno config check`
- **Prior art.** None in this repository; neno is greenfield. External references: the `example/c-vt-*` programs in the Ghostty repository (snapshot, render, effects, static linking) and zmx's attach and Control tests.

## Out of Scope

- macOS, browser and mobile Clients. A Windows Client is planned, but not for this release.
- Split panes, and more than one window per Host (ADR 0003).
- Restoring environment variables, including Python virtualenv or conda activation (ADR 0011).
- Restarting programs or replaying commands after a reboot, CRIU, and restoring process state of any kind.
- Attaching live across Releases: a Session from a Release the Client can't serve must be Moved or opened with an older Client.
- Kerberos/GSSAPI, and hardware security keys used without an agent.
- ProxyJump, ProxyCommand and host certificates (`@cert-authority`): P1.
- Settings screen, integrated remote file browser, terminal search, Kitty inline graphics, an unmanaged plain-SSH mode, a programmatic session CLI, and Fish shell support: P1 or later. (Local Sessions were here too; the `local-host` spec and ADR 0019 brought them in as the Local Host's Sessions.)
- Native image-paste protocols and agent-specific integrations. Drops are the generic mechanism.
- A GPU renderer (a later, optional path; see ADR 0014), screen-reader support (later, through AccessKit), and ARM64 builds.
- A self-updater for the Client, telemetry, accounts and cloud services.
- Root, sudo, package-manager installs, privileged daemons, SSH server configuration changes, systemd as a requirement, SFTP and SQLite.
- Guaranteeing that Sessions survive host policies that kill user processes at logout. neno diagnoses this but can't prevent it.

## Further Notes

- **Related specs.** Themes, the command palette and Recipes, all part of milestone 3, have their own specs in the tracker: `themes`, `command-palette` and `recipes`. The worker side of Recipes ships in the first `neno-server` Release.
- **Milestones.** Each one is testable before the next exists.
  1. **Server core:** the session worker, persistence, reboot recovery and Control, exercised with a simple attach command from any existing terminal, with no GUI.
  2. **Client core, headless:** SSH, installing and Updating `neno-server`, the bridge protocol and the configuration file, tested in CI against the container Hosts. The configuration skill is written here, as soon as the configuration format exists (ADR 0013).
  3. **GUI:** one window per Host, Tabs, terminal rendering, keys and the text clipboard.
  4. **Agent workflows:** Drops, image paste, Transfers and Alerts.
  5. **Hardening:** the compatibility matrix, performance budgets, ELF audits and release packaging.
- **Release artifacts:** the Client binary (with the embedded server), the standalone `neno-server`, SHA256SUMS, the release manifest (one immutable release ID shared by both binaries, with separate artifact hashes), LICENSES, an SBOM and separate debug symbols. All of them are built and checked, but a GitHub release publishes only the Client, as `neno-linux-x86_64`; the rest is kept as a workflow artifact (`.scratch/release-publishing/spec.md`). Builds use pinned Rust and Zig toolchains, the client in an AlmaLinux 9-compatible sysroot.
- **License:** MIT OR Apache-2.0 (ADR 0007). Every statically linked native library and every embedded font needs a license review.
- **Watch items:**
  - winit 0.31 is pinned to a beta, so watch for its release.
  - If iced's winit 0.31 upgrade merges before UI work starts, iced deserves a second look (ADR 0014).
  - libghostty-vt snapshot bytes may change between releases. That is why the plain-terminal-output path exists, and it must be kept working.
- **Open decision, deferred:** whether libraries that the system's own graphics driver loads count against the Client dependency contract. This only matters once an optional GPU renderer is added.
- **Requirement changes from the earlier spec:**
  - FR-004: exact match became backward compatibility.
  - FR-009: tabs only.
  - FR-015: removed.
  - FR-023: the client may load the display stack, and the server is static.
  - The daemon is gone.
  - SFTP and SQLite are gone.
  - GPUI was replaced by winit 0.31 with our own widgets.
