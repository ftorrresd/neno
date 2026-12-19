# neno

neno is a Linux desktop terminal whose shells live on remote hosts. Sessions keep running when the desktop disconnects, and come back after the host reboots.

## Language

### Where things run

**Client**:
The neno desktop app running on one computer.
_Avoid_: GUI, frontend

**Host**:
An account whose Sessions neno runs: a saved remote target (address, port, user and authentication settings), or this computer's own account. Its sessions belong to that account.
_Avoid_: Server (that is the `neno-server` program), remote, machine, host profile

**Local Host**:
The Host that is this computer's own account, reached without SSH. Its Sessions behave like any other Host's.
_Avoid_: localhost (that is an SSH address), local terminal

**Connection**:
neno's link to one Host, shared by every Tab of that Host in every Window.
_Avoid_: SSH connection, window

**Window**:
A neno window. It holds Tabs of any Hosts, each Host's Tabs kept together.
_Avoid_: Connection

**Tab**:
A view of exactly one Session inside a Window. It is labelled with the Session's name, or with the terminal title when the Session has no name.
_Avoid_: Pane, view, split

**Workspace**:
The saved set of open Windows and their Tabs, restored when neno launches.
_Avoid_: Layout

**Recipe**:
A named, saved set of Tabs, each with its Host, starting directory and commands, that neno opens in one step. Opening a Recipe again reuses the Sessions it created before, and its commands run only in Sessions it creates.
_Avoid_: Profile (that is the shell's login profile), preset, startup, layout

### Sessions

**Session**:
A persistent shell and its terminal state on a Host. It outlives the Tabs and Connections that show it. It may have a name, which is stored on the Host so every Client shows the same one.
_Avoid_: Terminal, PTY, shell, SSH session

**Alert**:
A Session asking for the user's attention, through the bell or a desktop-notification escape sequence. It marks the Session's tab, or the Session's entry in the new-tab menu while it is detached.
_Avoid_: Notification, bell (for the domain concept)

**Attach**:
To start showing a Session in a Tab. The opposite is **Detach**: the Session stops being shown but keeps running. Closing a Tab detaches. A Session is attached while any Client shows it, and detached while none does.
_Avoid_: Open, connect (for sessions), active (for an attached Session)

**Control**:
The right to type into a Session and set its size. One Client holds it at a time; whichever Client attached most recently takes it, and other attached Clients are read-only.
_Avoid_: Lease, leader, ownership

**Terminate**:
To end a Session on purpose from neno, killing its shell.
_Avoid_: Close, kill

**Ended**:
A Session whose shell has exited or been terminated. Its Tab closes and its saved state is deleted.
_Avoid_: Archived, closed, dead

**Interrupted**:
A Session whose shell died because its Host rebooted, but whose saved state survives. It stays Interrupted until something attaches to it.
_Avoid_: Crashed, stale, dead

**Recover**:
To start a fresh shell for a Session whose shell is gone, bringing back its screen, scrollback, working directory and history. Programs that were running are never restarted.
_Avoid_: Restore, resurrect, resume

**Working directory**:
The directory a Session's shell was in at its last prompt.
_Avoid_: CWD, current directory, PWD

### Releases

**Release**:
One version of neno. A Host can have several `neno-server` Releases installed side by side, and each Session runs on the Release that started it.
_Avoid_: Build

**Update**:
To have a Host's new Sessions run on a newer `neno-server` Release, at the user's request. Running Sessions stay on their own Release.
_Avoid_: Upgrade, migrate

**Move**:
To end the programs running in a Session and Recover it on a newer Release.
_Avoid_: Migrate, upgrade (for a Session)

### Files

**Drop**:
A local file or clipboard image delivered to a Host so that a Session can refer to it by path, whether it was dragged in or pasted.
_Avoid_: Attachment, upload

**Transfer**:
A file or folder copied on request between the Client's computer and a Host, in either direction, to a place the user chooses.
_Avoid_: SFTP, upload (on its own)

### The Panel

**Panel**:
The area at the right of a Window that shows Changes or Files for the visible Tab's working directory.
_Avoid_: Sidebar, drawer

**Changes**:
The Panel's view of the differences between two states of the git repository that holds the working directory, such as `HEAD` and the working tree. It only reads the repository.
_Avoid_: Diff view, git view, source control

**Files**:
The Panel's tree of the files under the working directory, on the Tab's Host.
_Avoid_: File browser, explorer

### Appearance

**Theme**:
A named set of colours for a Window: the terminal's colours and neno's own Tabs, title bar and dialogs. A Window takes the Theme of the Host whose Tab it shows. One Theme applies to every Host unless a Host sets its own. The user chooses it; the desktop's light or dark mode never switches it.
_Avoid_: Colour scheme, palette (that is the command palette), skin
