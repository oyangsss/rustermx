# Changelog

All notable changes to NexTerm are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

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

## [0.1.0] — first public preview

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
- **Import / export:** NexTerm JSON backups and WindTerm session files with a
  preview; passwords are never read from WindTerm.
- **Saved passwords:** Windows Credential Manager or the Linux Secret
  Service, or an Argon2id + ChaCha20-Poly1305 vault behind a master password;
  idle lock; encrypted `.nxbackup` exports that can carry saved passwords.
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
