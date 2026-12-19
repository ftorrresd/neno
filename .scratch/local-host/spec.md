# The Local Host

Status: ready-for-agent

The second of four specs, after `system-ssh` and before `many-hosts-per-window` and `edit-config`. It uses the vocabulary in GLOSSARY.md and follows ADR 0019. It reverses the `neno-mvp` spec's "local (non-remote) Sessions: P1 or later".

## Problem Statement

neno opens on a host picker, and every terminal in it lives on another computer. When I want a shell on my own computer (to edit a file, run `git`, or try something), I have to leave neno for another terminal, and I lose everything neno gives me: Sessions that outlive the window, Recovery after a reboot, Alerts and the Workspace. Connecting to a remote Host should be something I choose, not the only thing neno does.

## Solution

This computer's own account is a Host, the **Local Host**. neno reaches it without SSH by running its own `neno-server` here.

- **Its Sessions are real Sessions.** They keep running when their Tab closes and when neno quits. They come back after a reboot, raise Alerts, and are restored with the Workspace.
- **neno starts on it.** With nothing to restore, neno opens a window on the Local Host instead of the host picker.
- **Its shells see the desktop.** They inherit neno's environment, so `xdg-open`, `wl-copy` and graphical programs work from them.
- **Files need no copying.** A file dropped on a local Tab has its own path typed.

## User Stories

1. As a user, I want neno to open a shell on my own computer when it starts with nothing to restore, so that I can use neno as my everyday terminal.
2. As a user, I want connecting to a remote Host to be optional, so that neno is useful before I've configured any Host.
3. As a user, I want my local shells to keep running when I close their Tab, so that local work survives like remote work.
4. As a user, I want my local shells to keep running when I quit neno, so that restarting neno never kills a build.
5. As a user, I want my local Sessions restored in their Tabs when neno starts, so that I pick up where I left off.
6. As a user, I want a local Session to come back after my computer reboots, with its screen, scrollback, working directory and history, so that a reboot costs me nothing but the running programs.
7. As a user, I want Alerts from local Sessions (bells, OSC 9/777 notifications), so that a finished local build tells me.
8. As a user, I want local shells to inherit my desktop's environment (`DISPLAY`, `WAYLAND_DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`, `PATH`), so that `xdg-open`, `wl-copy`, `ssh` and graphical programs work from them.
9. As a user, I want a local Session that is Recovered after a reboot to get my desktop's new environment, so that it doesn't point at a display that no longer exists.
10. As a user, I want the Local Host shown as my computer's hostname, marked "local", so that I can tell it apart from remote Hosts.
11. As a user, I want to name the Local Host `local` in the config, Recipes and `neno --connect local`, so that I can refer to it everywhere.
12. As a user, I want to give the Local Host its own Theme with `[hosts.local]`, so that local and remote windows look different.
13. As a user, I want `neno config check` to reject SSH settings (`address`, `user`, `port`, `identity-file`) on `[hosts.local]`, so that I'm told the Local Host has no SSH.
14. As a user, I want the Local Host listed first in the host picker, so that I can always open a local window.
15. As a user, I want the Local Host to need no install step from me, so that it simply works.
16. As a user who installs a newer neno, I want the Local Host to start new Sessions on the newer `neno-server` at once, without asking, so that local Sessions get fixes without a prompt.
17. As a user, I want my running local Sessions to stay on their own Release after I install a newer neno, so that installing never disturbs them.
18. As a user, I want a file dropped on a local Tab to have its own path typed, quoted for the shell, so that nothing is copied needlessly.
19. As a user, I want Shift+drop on a local Tab to behave the same, so that there's no pointless copy into the same filesystem.
20. As a user, I want Ctrl+Shift+V with an image on the clipboard to save it as a file on this computer and type its path, so that image paste works locally as it does remotely.
21. As a user, I want Upload… and Download… left out of the palette for the Local Host, so that I'm not offered copies to the computer I'm on.
22. As a user, I want `neno get FILE` in a local Session to copy the file into my Downloads folder, as it does remotely, so that the command behaves the same everywhere.
23. As a user, I want Recipes to open Tabs on the Local Host (`host = "local"`), so that a project's local and remote Tabs open together.
24. As a user, I want terminal queries in local Sessions answered from the attached window's presentation facts, as remote ones are, so that programs see the right colours and sizes.
25. As a user, I want local Sessions renamed, listed and Terminated like remote ones, so that one set of habits covers both.
26. As a user, I want `neno --doctor` to report the Local Host's findings (logind killing processes at logout, a noexec home), so that I know when local Sessions won't survive.
27. As a user, I want local Sessions that ended at logout reported like remote ones, so that I learn why they went.
28. As a user, I want a local Session's bridge process restarted by itself if it dies, so that a crash in neno never strands my Tabs.
29. As a user whose computer is also a Host that I reach over SSH from elsewhere, I want the same Sessions in both places, so that there's one set of Sessions per account.
30. As a developer, I want the Local Host tested in a sandbox with its own home and XDG directories, so that tests never touch my real Sessions.

## Implementation Decisions

- **Reaching it:** the Local Host's Connection uses the client core's local-process launcher, which today serves only tests. Each channel is a child process running `neno-server bridge --stdio` or `transfer --stdio` of an installed Release. No mux and no SSH are involved.
- **Installing:** the embedded `neno-server` is installed into the same per-user releases directory a remote Host uses, with the same steps: lock, private staging, the `version --sha256` check, and an atomic rename. This happens when the Local Host first connects after neno starts. A development build without an embedded server installs the one `NENO_SERVER_BIN` names, as today.
- **Updates:** the Local Host never asks. New Sessions run on this Client's Release, and running Sessions stay on theirs. Releases no Session uses are deleted as on any Host.
- **Its environment:** a Local Host Session's shell starts from the environment of the neno that creates it, minus the variables neno sets itself (`TERM`, `COLORTERM`, `NENO_*`), instead of the scrubbed environment remote Sessions get.
  - The environment travels in the create request and in the attach request that Recovers a Session. These are new protocol fields: added, never renumbered.
  - Recovery uses the Recovering neno's environment, so a Session Recovered after a reboot sees the new desktop (ADR 0011 still holds: nothing of the old environment is restored).
  - Remote Sessions are unchanged.
- **Its name:** `local` is a reserved Host name.
  - `[hosts.local]` may set `theme` and `clipboard-write`; SSH settings there are a config error.
  - Recipes, `neno --connect local` and the Workspace use it.
  - The UI shows the computer's hostname followed by "local".
  - An ssh_config alias called `local` is shadowed, and `neno config check` warns about it.
- **Startup:** with nothing to restore, neno opens a window on the Local Host with a new Session. ADR 0003 still holds until `many-hosts-per-window` lands, so the Local Host has a window of its own like any Host. The host picker lists the Local Host first.
- **Files:**
  - A drop or Shift+drop on a local Tab types each file's own absolute path, quoted under the existing Drop rules for when typing is safe. Nothing is copied.
  - Image paste writes a Drop through the local bridge, into this computer's drops directory, and types its path.
  - Upload… and Download… aren't offered when the current Tab is on the Local Host.
  - `neno get` is unchanged.
- **Connection states:** the Local Host goes from connecting through installing to connected, and never needs a login. A dead bridge reconnects with the usual backoff.
- **Diagnostics:** `neno --doctor` runs the same findings for the Local Host as `neno-server doctor` does on a Host, and the logout report covers local Sessions.
- **Docs:** ADR 0019, the glossary's **Host** and **Local Host** (already updated), AGENTS.md, the configuration skill's section on `[hosts.local]`, and the `neno-mvp` spec's out-of-scope line.

## Testing Decisions

- A good test drives the client core's `HostSessions` and `Connection`, or the app's headless window, against a Local Host in a sandbox. It asserts what a user observes: Sessions that outlive their Tab, a screen brought back after a simulated reboot, the environment a shell sees, the path typed for a drop, a window opened at startup.
- **The seam** is the existing sandboxed local Host used by the app's tests (its own home, XDG directories and runtime directory, bridges started directly), which becomes the product's own path. `Sandbox::reboot` simulates reboots.
- **Cases:**
  - a first connect installs the Release;
  - Sessions survive a closed Tab and the Client's exit;
  - Recovery after a simulated reboot gets the new environment;
  - an environment variable set in the Client appears in a new Session, and neno's own variables don't leak;
  - `[hosts.local]` SSH settings are refused by `neno config check`;
  - a drop types the original path and copies nothing;
  - image paste on a local Tab;
  - Upload… and Download… are hidden;
  - startup with an empty Workspace opens a Local Host window;
  - a killed bridge reconnects.
- **Prior art:** the app's connection and Tab tests against local bridges, its Drop and image-paste tests, the client core's Recovery tests, and the server's Recovery tests that use `NENO_TEST_BOOT_ID`.

## Out of Scope

- Windows that hold Tabs of several Hosts (`many-hosts-per-window`).
- A local shell owned by the Client that dies with its Tab.
- Refreshing a running local Session's environment when the desktop session changes.
- Opening the config file in an editor (`edit-config`).
- A Local Host on Windows.

## Further Notes

- **Sessions shared over SSH:** the Local Host's Sessions are the account's own Sessions. If someone reaches this computer as a remote Host over SSH with the same account, they see the same Sessions. That's intended.
- **What `system-ssh` provides:** the local-process launcher stays when the SSH launcher is replaced.
