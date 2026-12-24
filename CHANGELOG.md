# Changelog

All notable changes to RustermX are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.3.1] — 2026-12-24

### Added
- **Come back to the same shell** after a lost connection (Settings › SSH, or
  per session): the shell runs in tmux on the server, so programs go on while a
  VPN is down and the tab returns to them. Needed on Windows, which ends every
  connection of a VPN when that disconnects. Off by default; needs tmux on the
  server. Closing the tab ends the shell.

### Changed
- A server that does not answer is given about 10 minutes instead of 2 before
  the connection counts as lost, and Windows no longer gives up after about 20
  seconds: the terminal goes on where it was when the network returns.
- A new install starts in *Match terminal theme*: choosing a terminal theme
  recolours the whole window. Existing settings keep their mode.
- Settings › Appearance: the terminal theme can be chosen here with a live
  preview, related options are grouped, and *Reset appearance* resets only this
  page.

### Fixed
- Empty checkboxes, radio buttons and slider rails were almost invisible in
  dark themes.

## [0.3.0] — 2026-12-23

### Added
- **macOS**: a disk image for Apple Silicon and Intel (macOS 11 or newer), with
  Cmd shortcuts, passwords in the Keychain and system notifications. Not
  notarized by Apple yet, so the first start has to be allowed in System Settings.
- **Import from MobaXterm**: `MobaXterm.ini` and exported session files, with
  folders, key files, SSH gateways (as jump hosts) and proxies.
- **Import from Termius**: host lists as CSV, in the columns of Termius's own
  template. Termius itself cannot export its hosts to a file.
- Passwords of either program are not imported; the sessions ask for them.

## [0.2.1] — 2026-12-23

### Fixed
- **RustermX did not start on many Windows computers**, such as a fresh
  Windows 10 or Windows Server 2019: it needed the Visual C++ Redistributable,
  which is not part of Windows. It is now included in the program.
- Windows without a usable OpenGL (servers, virtual machines, remote desktops)
  uses DirectX 12 instead, also without a graphics card.
- When RustermX cannot start, a message says why. Before, nothing happened.
- The installer refuses Windows versions older than Windows 10 1809 and
  Windows Server 2019, which RustermX cannot run on.

## [0.2.0] — 2026-12-23, first public beta

RustermX is an SSH terminal and SFTP / FTP / FTPS file manager for Windows and
Ubuntu. This is a beta: please keep another way into important servers, and
report what goes wrong. The packages are not code-signed, so Windows
SmartScreen shows a warning.

### Security

From a review before the first public release:

- **File names sent by a server are checked.** A hostile server could name a
  file so that downloading a folder wrote outside the chosen folder. Such names
  are left out, and names this system cannot use stop the download before
  anything is written.
- **A known server that presents a key of another kind** is no longer shown as
  just an unknown host. RustermX asks for the recorded kind of key first, and
  warns clearly if the server does not have it.
- Settings, sessions, known hosts and the vault can be read by your user only
  (Linux).
- Programs on a server can set the clipboard only from a tab you are looking
  at, and never while RustermX is locked.
- The licences of all included libraries come with the packages
  (`THIRD-PARTY-LICENSES.txt`).

### New name: RustermX

- NexTerm is now called **RustermX**, with a new logo: two prompt chevrons that
  meet as an X. The program file is `rustermx`, and the log level is set with
  `RUSTERMX_LOG`. Older entries below use the new name too; screenshots taken
  before still show the old one.
- Settings, sessions, themes, known hosts, the vault and passwords saved by
  NexTerm are taken over on the first start. The old folders are not changed.
- The Windows installer and the `.deb` replace an installed NexTerm.
- Encrypted backups are now `.rxbackup` files; `.nxbackup` still opens.

### Port forwarding and everyday work

Screenshots: `docs/screenshots/productivity/`.

#### Added
- **Port forwarding** for SSH sessions: local, remote and SOCKS5 (`-L`, `-R`,
  `-D`), in the session editor. The arrows in the tab header show which ports
  are open and why one is not. Changes reach connected tabs at once, and the
  ports come back after a reconnect. Ports open on 127.0.0.1 unless you enter
  another address; the editor warns when other computers can reach one.
- **Import of `~/.ssh/config`** (File › Import): hosts, users, ports, keys, jump
  hosts and port forwardings, with a preview. `Include` is followed. What
  cannot be taken over (`Match` conditions, `ProxyCommand`) is listed.
- **Snippets**: saved commands with placeholders such as `{{service=nginx}}`,
  in the command palette, the terminal's right-click menu and their own window.
- **Edit files on the server** (F4 or right-click › Edit in the file panel):
  the file opens in your editor and each save is sent back. If the file changed
  on the server meanwhile, RustermX asks instead of overwriting it.
- **Interrupted transfers continue** where they stopped, by themselves once
  the tab is connected again, over SFTP and FTP. The last part of what is
  already there is compared first; if it differs, the file starts over.
- **SSH keys**: create an Ed25519 key, and *Log in with a key…* in the tab's
  … menu adds it to `authorized_keys` on the server and to the session.
- **Finished commands**: when a command ran for 10 s or more in a tab you are
  not looking at, its tab gets a dot and a message appears, or a system
  notification when RustermX is in the background. The command itself is not
  shown. Settings › Terminal changes the time or turns it off.

#### Fixed
- The file panel stayed on "connecting" or failed when it was opened while the
  tab was still connecting.
- Reconnects and transfers also go on while the window is minimised.

#### Known limits
- What is needed to continue a transfer is kept until RustermX closes, not
  longer.
- Commands inside tmux or screen are not noticed when they end.
- Snippets are not part of exports and backups.

### Automatic reconnect

Screenshot: `docs/screenshots/reconnect/`.

#### Added
- **SSH and SFTP tabs connect again by themselves** when the network drops
  them: after 1, 2, 5, 10, 20 and 30 s, then once a minute. A bar shows the
  next attempt, with *Reconnect now* and *Stop*. The output so far stays, and
  what a full-screen program left switched on (its screen, mouse reports) is
  undone.
- Only network failures are retried. A shell that ended, *Disconnect*, a
  refused login and a changed host key are not. While RustermX is locked the
  attempts wait, and start right after unlocking.
- After the computer slept, the server is asked for a sign of life at once,
  so a dead connection is noticed in seconds instead of minutes.
- Settings › SSH › *Reconnect automatically* (on by default).

#### Known limits
- The server starts a new shell: programs that were running there end unless
  they run in tmux or screen. The session's start-up command runs again.
- A host key accepted with *Trust once* is asked about again.
- FTP tabs are not reconnected by this.

### Clipboard, stability, motion

Screenshots and a recording are in `docs/screenshots/clipboard-motion/`.

#### Fixed
- **"Not Responding" on paste.** The clipboard was read on the window's own
  thread. When the application that owns the clipboard is slow to answer
  (Excel, a browser, remote desktop), the whole window waited for it: with an
  owner that takes 6 s, one frame took 6,011 ms and Windows reported the
  window as hung. The clipboard now has its own thread and a 2 s limit, after
  which a short message appears; in the same test the longest frame is 32 ms.
- **A large paste could hang an SSH connection for good.** When both sides
  were sending at once, each waited for the other to read. Reading no longer
  waits for writing.
- These no longer run on the window's thread either: saving settings,
  sessions and state, master password checks, encrypted export and import,
  the credential store, and the system's file dialogs.
- A terminal that changes size step by step (dragging the window edge, a
  sliding panel) tells the server its new size once, not at every step.

#### Added
- **Copy and paste keys**: Ctrl+Shift+C or Ctrl+Insert copies, Ctrl+Shift+V or
  Shift+Insert pastes, in SSH and local tabs. All can be changed in the new
  Settings › Keyboard & clipboard page. Options: Ctrl+C copies when text is
  selected, Ctrl+V pastes, copy on select, paste with the middle button
  (Linux).
- Copied text has no trailing spaces, and lines the terminal wrapped are
  joined again. *Copy as rich text* keeps the colours. "Copied" shows briefly.
- **Questions before pasting** several lines into a program without bracketed
  paste (Paste, Paste as single line, Cancel, *Don't ask again*), and before
  pasting more than 5 KB (adjustable). *Remove the line end at the end* is an
  option.
- A large paste is sent in pieces, shows its progress, and stops with Esc.
- **Right-click menu in the terminal**: copy, paste, select all, find, clear,
  save output, session log, split, theme and font; on a link, a path or an IP
  address also open or copy it, and *Open in file panel* for a path. Arrow
  keys, Enter, Esc and first letters work. Right-click can paste instead
  (*Right-click action*).
- Alt+drag selects a block, triple click a line, double click a whole path or
  address (the separators can be changed), Ctrl+click opens a link.
- **Theme and font menus**: search, groups, colour swatches, fonts in their
  own face, preview on hover or with the arrow keys, Esc to go back; size,
  line height and letter spacing in the font menu.
- Short animations for menus, dialogs, tabs, panels and messages, and hover,
  pressed and focus states on buttons, rows and tabs. *Reduce animations* in
  Settings › Appearance turns motion off, and so does the system's own
  setting (*Animate anyway* overrides that).

#### Changed
- **In a terminal, Ctrl+C always interrupts and Ctrl+V goes to the program**
  unless the two options above are on. Before, both copied and pasted.
- Right-click in a terminal opens the menu by default.
- The session list draws only the rows that are visible.

#### Known limits
- Submenus open at once on hover, without a delay.
- On Linux, the middle button still reads the selection on the window's
  thread (this is inside the windowing library).
- Hidden links (OSC 8) are not recognised; visible addresses are.
- Fonts installed on the computer are listed in the interface font.

### Appearance persistence, manual lock, terminal fonts

Screenshots are in `docs/screenshots/appearance-lock/`.

#### Fixed
- **The terminal theme did not stick.** The ⋯ › Terminal theme menu only
  set a theme for that one tab. A new tab, or the next start, showed the
  default again (the tab's choice was also saved with the open tabs, so only
  restored tabs kept it). A pick now changes the default for every tab (saved
  in the settings). *This session* (saved with the session) and *This tab*
  (until it closes, not saved) are chosen at the top of the menu, which says
  when a session or tab theme hides the default. Every open tab without its
  own theme changes at once. *Follow interface* (RustermX Dark or Light, as the
  interface) is one of the choices and is saved too. Older settings files open
  with their theme kept and defaults for new values; settings, sessions and
  state are written to a temporary file and renamed (no half-written files
  after a crash).

#### Added
- **Lock** (lock button in the title bar, Ctrl+Shift+L, File › Lock, the
  command palette, "Lock" in the status bar). It uses the existing master
  password; without one, Lock offers to set it. While locked, nothing of the
  workspace is drawn (no terminal text, tab titles, sessions or files),
  keyboard input and dropped files are refused, the window title is
  "RustermX — Locked", and connections, keepalives and transfers keep running;
  their output is kept. The decrypted vault and the passwords typed during
  connections are wiped from memory and read again after unlock. After five
  wrong passwords, attempts wait 5 s, then 15 s, then 30 s.
- Automatic lock (Settings › Security): after 5–60 minutes idle, when the
  computer locks its screen or sleeps (Windows session state, logind on
  Linux), when minimised, and *every time RustermX starts*.
- **Terminal fonts bundled** (regular and bold): JetBrains Mono, Fira Code,
  Cascadia Code, Cascadia Mono, Source Code Pro, IBM Plex Mono, Hack, Ubuntu
  Mono, Roboto Mono, Inconsolata, Victor Mono, Geist Mono and Commit Mono,
  with their licences in `assets/fonts/terminal/`. Installed monospace fonts
  (Nerd Fonts included) are found by reading the font files, and listed under
  *Installed*.
- Font picker (Settings › Terminal, ⋯ › Font, Edit session): each bundled
  font shown in its own face with `0O 1lI {}[] => != ->`. Hovering previews
  it in the open terminals, a click applies it, Esc keeps the old one. Font
  and size can be the default or a session's own.
- Letter spacing (−1 to 2 px), font weight (normal / bold), ligatures on or
  off (for fonts that have them). Bold text uses the real bold face instead
  of being drawn twice.
- Settings › Security › *Hide the window from screenshots and screen sharing*
  (Windows).

#### Changed
- Font, size, spacing and weight changes apply to every open terminal at
  once; the new column and row count is sent to the server (no reconnect).
- A tab's own theme is no longer saved with the open tabs.

#### Not in this round
- Appearance profiles (named theme + font + size sets) and a separate
  appearance export (Export already includes the settings, without secrets).
- Iosevka Term (its release package is 178 MB) and a Nerd Font download:
  installed copies of either are listed under *Installed*.
- Italic faces: italics are slanted by the renderer.
- Clearing the clipboard after copying a password: RustermX never copies
  saved passwords to the clipboard.

### Bugfix & Polish

Fixes for file transfers, terminal themes, the terminal scrollbar and the
window frame. Screenshots are in `docs/screenshots/bugfix/`.

#### Fixed
- **SFTP upload by drag and drop did nothing.** On Wayland the windowing
  library (winit 0.30) has no file drag-and-drop, so drops never reached
  RustermX. On Windows and X11 a drop was ignored unless the (now hidden by
  default) file panel was open and the last known pointer position was
  inside it; the OS sends no pointer moves during a drag, so that position
  was stale. Files dropped anywhere on the window of an SSH, SFTP or FTP tab
  now upload to the remote folder shown, opening the file panel (and SFTP)
  when needed. On Wayland desktops RustermX runs through XWayland by default
  so drops work (Settings › General; off for native Wayland, without drops).
- **Unclear download location.** Downloads went to the hidden local pane's
  folder. They now go to Settings › General › Default download folder (the
  system Downloads folder unless set), or to a folder asked for each time
  ("Always ask where to save"); with both panes shown, to the local folder
  shown. Every transfer row shows its full destination, and a finished
  download shows a toast with *Show in folder* and *Open*.
- **Clipped transfer list.** Rows were three lines in 40 px. Rows are now
  44 px with two painted lines (name and destination; a 3 px bar with
  size · speed · time left, or the error), the list scrolls, and its height
  can be dragged.
- **Terminal theme changes had no visible effect in some cases.** Hovering a
  theme previewed the header only (the preview was set after the terminal had
  been drawn and cleared before the next frame); "Inherit" ignored a light
  interface; header text kept the interface colours, unreadable on a light
  terminal in a dark interface. The preview now reaches the terminal, Inherit
  follows the interface (new *Default theme (light interface)* setting), and
  the header, the active tab and the pane bar take their colours from the
  terminal theme.
- **Terminal scrollbar could not be clicked or dragged, and lagged.** It was
  only painted, and its position formula never reached the bottom of the
  track. The thumb can now be dragged, a click on the track pages up or down,
  and the position is exact while output streams.

#### Added
- Upload files… / Upload folder… (toolbar and context menu of the remote
  pane, "Upload files here…" on folders), Download and *Download to…*; rows
  dragged between panes can be dropped on a folder row.
- Name conflicts ask *Overwrite / Rename / Skip* with *Apply to all*;
  Rename keeps both ("report (1).pdf").
- *Open in terminal* (cd to a remote folder) and *Show in folder* in the file
  panel; the panel's width or height is remembered.
- A Transfers window, opened by clicking "Transfers" in the status bar, which
  now shows the active count, overall progress and failures.
- RustermX's own title bar: logo, menus, drag area and minimise / maximise /
  close (46 × 36, close turns red). Double-click the title bar or the empty
  tab bar to maximise or restore; edges resize the window. *Use native window
  decorations* (Settings › General) brings back the system's.
- "Save for this session" in the tab theme menu: the theme is stored in the
  session and used on every connection.

#### Changed
- The tab theme menu groups themes into Dark and Light and checks the one in
  use.
- The sidebar highlights the session of the focused tab; long group names
  are shortened in the middle, with the full name on hover.
- One toast component everywhere: bottom right above the status bar, closes
  after 5 s (not while hovered), errors stay until closed, optional buttons.

#### Not in this round
- Following the terminal's directory in the file panel (OSC 7).
- Renaming a tab by double-clicking it.
- Pointer-accurate OS drops onto a folder row: the windowing library reports
  no pointer position during an OS drag, so OS drops go to the folder shown.

### Visual refinement and design system

A calmer, denser interface. No connection, transfer or credential code
changed. Screenshots are in `docs/screenshots/design/`.

#### Added
- **Design tokens** (`src/ui/tokens.rs`): the one place colours, sizes,
  radii and text steps are defined. Dark and light sets with the same
  structure; the editor background and the accent come from the active
  tab's terminal theme, so changing a theme recolours the chrome at once,
  without a restart. Tests check primary-text contrast (WCAG AA, 4.5:1) in
  both modes and that the default accent is not blue.
- **Bundled fonts** (SIL OFL, in `assets/fonts/`): Inter for the interface,
  JetBrains Mono (the no-ligature "NL" build) for the terminal and technical
  data. No network access at runtime.
- **Vector icon set** (`src/ui/icons.rs`): one 16 px, 1.5-stroke line style
  for every control; emoji and symbol glyphs are no longer used as icons.
  Small coloured OS / distribution marks in the session list are the only
  colour in the sidebar.
- **Command palette** (Ctrl+K or Ctrl+Shift+P, or the search box in the
  toolbar): open tabs, saved sessions, commands and themes (hover a theme to
  preview it). It replaces the tab switcher.
- **Terminal gutter** (View › Terminal, or Settings › Terminal): an optional
  `[HH:MM:SS]` arrival-time column and / or line numbers, off by default.
  Times are when RustermX received each line.
- **Operating system** per session (session editor), with *Auto* guessing it
  from the name, group, tags and host.
- New settings: *Compact mono UI*, *Show user@host under each session*,
  *Dual-pane file panel*, *Reduce motion*, *Accent from the terminal theme*,
  timestamp and line-number gutters. The sidebar width is remembered.
- `examples/design_tour.rs` (the screenshots) and `examples/render_bench.rs`
  (terminal frame-time benchmark).

#### Changed
- **Toolbar** (36 px): sidebar toggle, a "New ▾" split button, the palette
  box and icon-only ghost buttons with tooltips. The theme picker moved to
  the palette, the tab's "⋯" menu and Settings.
- **Sidebar:** one-line rows (OS icon and name; user@host in mono on hover
  or on an optional second line), selected row with a 2 px accent bar,
  status dot only while connecting, connected or failed, collapsible group
  headers with counts, flat search, sort as an icon menu.
- **Tabs:** flat; the active tab has the editor background, a 2 px accent
  line and medium-weight text; × only on hover or the active tab; a closed
  connection shows its title in muted italics.
- **Session header:** a mono breadcrumb (`ssh › user@host:port › name`),
  grid size, zoom and icon buttons; Disconnect turns red on hover; other
  actions are in the "⋯" menu.
- **Terminal:** 10 px inner padding, a thin 6 px overlay scrollbar that
  fades in while scrolling or near the edge, selection in the theme's
  selection colour.
- **File panel:** closed by default (Ctrl+Shift+E), one pane with a flat
  Local | Remote switch (dropping rows on the other side's button
  transfers them), clickable breadcrumb path (Ctrl+L to type one),
  Name / Size / Modified columns with sizes right-aligned in muted mono,
  neutral folder icons and dimly tinted file icons by extension.
- **New tab:** no hero or cards: a left-aligned column (max 640 px) with a
  one-line quick connect, Start / Recent / Saved sessions lists (OS icon,
  name, muted host) with ↑↓ and Enter, live filtering and a shortcut line.
- **Status bar:** 24 px, small muted text; colour only for errors.
- Radii are 4 px (6 px for menus and windows); flat widgets, no gradients
  or glows, a subtle shadow on floating menus only; hover fades take
  120 ms and are turned off by *Reduce motion*.
- Text uses three steps: small (meta), body, title.
- The app icon is a flat graphite tile with a warm accent.
- Settings file version 2. On first start, values that were never changed
  move to the new defaults: terminal font JetBrains Mono at 13.5 px,
  interface text 12.5 px, the warm accent, and the file panel no longer
  opening with every SSH session.
- Zoom steps from an off-grid size go to the nearest whole step in that
  direction (13.5 → 14 or 13).

#### Removed
- The welcome page (the New tab page replaces it) and the tab switcher
  (the command palette replaces it).

#### Performance
- Terminal frame time while streaming 400 lines per frame at 14 px
  (`render_bench`, release build): 0.48 ms, against 0.58 ms before. The
  ligature build of JetBrains Mono doubled layout time (and drew ligatures),
  so the no-ligature build is bundled.

### Fixed
- **New Tab no longer duplicates the active session.** It used to open (and
  connect) a second copy of the current SSH tab, asking for authentication
  again. It now opens an empty landing page (local terminal, saved session,
  new SSH session, quick connect); nothing connects until you choose.

### Added
- **View menu** in a new menu bar: Panels (session explorer, toolbar, tab
  bar, SFTP file manager, transfer queue, status bar), Terminal (zoom, full
  screen), Workspace (single / vertical / horizontal split, reset and default
  layout) and Tabs (show all, hide, manage hidden tabs, switcher, duplicate,
  reopen closed, close others).
- **Hidden tabs:** hide a tab without disconnecting; a manager lists, restores
  and closes hidden tabs, one or several at a time.
- **Tab bar:** drag to reorder, pin, rename (double-click), middle-click to
  close, a context menu (reconnect, duplicate, hide, move to split, copy
  connection details, close others / to the right), status dots, a
  searchable tab switcher (Ctrl+Shift+P) and an overflow button. Closing
  connected tabs in bulk asks first; Ctrl+Shift+R reopens a closed tab.
- **Split view:** resizable two-pane layout, maximize / close pane, focus the
  other pane (Ctrl+Shift+O), drop a dragged tab into a split.
- **Terminal zoom:** Ctrl+mouse wheel, Ctrl+= / Ctrl+- / Ctrl+0 and header
  buttons; per tab by default or global; configurable range and step; a
  short "Terminal zoom: 16 px" notice. The PTY is resized; nothing reconnects.
- Settings: *New tab opens*, Workspace options (tab bar, transfer queue, tab
  dragging, split view, default layout) and Zoom options.
- The workspace (tab order, titles, pinned, hidden, split, per-tab zoom) is
  restored on start-up when *On startup* restores tabs, without reconnecting.

### Changed
- `state.json` is now version 2 (adds a `workspace` snapshot); version 1
  files still load. Settings gained new fields with defaults; older files
  load unchanged.

## [0.1.0] — first preview, not published

### Added
- **Sessions:** groups, tags, colours, search, duplicate, drag and drop,
  favourites and recent connections; atomic saves, and a damaged session
  file is set aside instead of overwritten.
- **SSH terminal:** password, private key (with passphrase), SSH agent
  (OpenSSH agent / Pageant) and keyboard-interactive authentication; jump
  hosts; SOCKS5 and HTTP proxies; host-key verification with a changed-key
  refusal; keepalive and reconnect.
- **Terminal:** full VT emulation (alacritty_terminal), true colour, mouse
  reporting, bracketed paste, scrollback search, configurable scrollback,
  session logging, save output, font choice, colour themes. Local shell tabs
  (PowerShell on Windows, your login shell on Linux).
- **File manager:** dual-pane SFTP, FTP and FTPS (explicit and implicit TLS)
  browser with a transfer queue, parallel transfers, drag and drop from the
  desktop, rename, delete, new folder, permissions and progress reporting.
- **Import / export:** RustermX JSON backups and WindTerm session files with a
  preview; passwords are never read from WindTerm.
- **Saved passwords:** Windows Credential Manager or the Linux Secret
  Service, or an Argon2id + ChaCha20-Poly1305 vault behind a master password;
  idle lock; encrypted `.rxbackup` exports that can carry saved passwords.
- **Diagnostics:** memory, CPU, connections, transfers, background tasks and
  startup time, with a copyable report.
- **Packaging:** Windows installer and portable zip; Ubuntu `.deb`, AppImage
  and tarball; SHA-256 checksums; CI on Windows and Ubuntu.

### Known limitations
- Builds are not code-signed.
- The Linux Secret Service backend and the Linux packages are built and
  checked in CI, not on a real Ubuntu desktop by the developers yet.
- Telnet, serial and raw sessions are not supported (WindTerm records of
  those kinds can only be imported as another protocol).
