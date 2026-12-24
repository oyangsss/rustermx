# RustermX — Technical Architecture

This document is the architecture contract for all eight phases. Phases 1–7
are implemented; later phases add modules that plug into the seams described here
without changing them.

## 1. Goals that shape the design

| Goal | Consequence |
|---|---|
| Native, lightweight, fast start | egui + eframe on the **glow** (OpenGL) renderer; on Windows wgpu (DirectX 12) is the fallback where OpenGL is missing (`main.rs::renderer`); no webview, no accesskit in the default build. Immediate-mode UI with *reactive* repaints: an idle window renders no frames. |
| Cross-platform (Windows 10/11, Ubuntu 22.04/24.04/26.04) | Only portable crates; OS-specific code lives in `utils/` behind `cfg`. X11 and Wayland both compiled in on Linux. |
| Security by default | Secrets never live in config files, exports or logs. Host keys are verified by default. Insecure protocols are never chosen silently. |
| Robust persistence | Versioned, tolerant file formats; atomic writes; a corrupt file is quarantined, never silently overwritten. |
| Phases stay compatible | One library crate with stable module seams; the UI talks to the core only through `Action`s and, from Phase 2, through events and channels. |

## 2. Crate layout

```
rustermx (lib)                    rustermx (bin: src/main.rs)
├── core/                        logging, paths, Bootstrap, eframe::run_native
│   ├── session.rs     SessionConfig, Protocol, AuthMethod, CredentialState, groups
│   ├── settings.rs    AppSettings (TOML), sanitize()
│   ├── state.rs       PersistedState v2 (workspace snapshot, recents, window)
│   ├── workspace.rs   tabs by id: order, pinned/hidden, split panes, closed-tab
│   │                  history, snapshots (pure data, unit-tested)
│   └── event.rs       EventBus: bounded channel from workers to the UI
├── session/
│   ├── manager.rs     SessionStore: CRUD, groups, search, sort, sessions.json
│   └── exporter.rs    rustermx.export bundles, import with remapping
├── themes/            palette (Rgb, TerminalTheme), 26 presets, ThemeManager
├── ui/                all egui code; no I/O except via app methods
└── utils/             atomic fs, app paths / portable mode, process stats
```

Planned modules (added by later phases, no changes to the above required):

```
├── ssh/        (Phase 2)  connection actor, auth, known_hosts, channels, jump hosts, proxies
├── connections.rs (Phase 2) starts, polls and prunes the terminals of tabs
├── terminal/   (Phase 2/4) alacritty_terminal grid, PTY for local shell, renderer widget
├── sftp/       (Phase 3)  russh-sftp client on the SSH connection, transfer queue
├── session/importers/ (Phase 5) json.rs (lenient JSON), windterm.rs, mobaxterm.rs, termius.rs, ssh_config.rs
├── ftp/        (Phase 6)  FTP/FTPS client (suppaftp + rustls), connection task, TLS config
├── security/   (Phase 7)  credential backends (OS store, vault), crypto, Slot helper
└── packaging/  (Phase 8)  Inno Setup script, portable zip, .deb / AppImage / tarball scripts; .github/workflows
```

## 3. Runtime model

### 3.1 UI thread
`RustermXApp` (src/app.rs) owns all state the UI shows. Each frame:

1. `handle_shortcuts` reads input.
2. Views render from `&mut RustermXApp` and **push `Action`s** instead of mutating
   shared structures mid-frame (sidebar, tabs, dialogs, editors).
3. `app.apply()` drains the queue once and performs the mutations, saves and
   notifications. This keeps borrow scopes simple and gives a single place to add
   undo, logging or permission checks later.
4. `persist()` hands debounced writes (settings/state after 600 ms, sessions
   immediately when dirty) to the saver thread.

**Nothing that can wait runs on this thread.** The clipboard (`utils::clipboard`,
a thread with a 2 s limit: reading it asks the program that owns it), saving
(`utils::saver`), file dialogs, key derivation, export/import and the credential
store (`ui::background`, `utils::task`) answer through channels polled each frame.
Debug builds (or `RUSTERMX_PERF=1`) log every step over 50 ms (`utils::perf`).

Repaint policy: egui repaints on input. The only timed repaints are the save
debounce, toasts while visible, the status-bar memory readout (every 2 s, optional)
and the diagnostics window (1 s, only while open). Measured idle CPU of the release
build: 0 ms over 20 s. A focused terminal with cursor blink on adds one repaint per
blink phase; terminal output repaints only when bytes arrive.


### 3.1.1 Tabs, panes and connections
A tab is identified by a `u64` id that never changes; its position, pinned
and hidden flags, title and zoom live in `core::workspace::Workspace`.
Terminals, file managers and transfers are keyed by that id
(`RustermXApp::terminals`), and `prune_terminals` drops a connection only when
its tab leaves the workspace. So reordering, hiding (`hidden_at` is set, the
tab stays in the list) and moving a tab into a split pane change the
workspace model only; no connection is opened or closed. New Tab creates a
`TabKind::NewTab` landing tab; only an explicit choice there (or Duplicate /
Reopen closed tab) starts a connection. Tab actions are applied in
`workspace_ops.rs`.

The split view is two panes: the focused pane shows the active tab, the
other shows `Split::other`. Each pane draws its own terminal, which computes
its rows and columns from its rectangle and per-tab font size and sends a PTY
resize when they change; zoom therefore costs one resize message, never a
reconnect. `RustermXApp::run_frame` is the whole frame, so the integration
tests (`tests/workspace_integration.rs`) run the real app headless against an
in-process SSH server and count connections and window-change requests.
### 3.2 Background work (Phase 2)
A single multi-threaded **Tokio runtime** (`ssh::runtime()`, 2 workers named
`rustermx-net`) is created lazily on the first connection, so startup cost is
unchanged for users who only manage sessions.

```
UI thread ──ConnCommand (unbounded mpsc)──▶ SSH task (one per terminal tab)
   ▲  Input / Resize / Close                  │ russh::client::Handle
   │                                          ├─ jump hosts: direct-tcpip channel → next hop
   │                                          └─ shell channel ─▶ VT parser ─▶ Term grid
   └── ConnEvent (std mpsc) + request_repaint ◀── State / Prompt / Banner / HostKeyMismatch
```

* **Terminal tabs own their connection.** `RustermXApp::terminals` maps the stable
  tab id to a `TerminalSession`; closing the tab drops it, which closes the
  channel and the transport. Opening the same saved session twice gives two
  independent connections. The SFTP subsystem opens as another channel on the
  same transport (see 3.5).
* **Output never queues in the UI.** The SSH task feeds bytes straight into the
  shared `Term` (`Arc<FairMutex<Term>>`) and asks for a repaint; the UI paints
  whatever the grid holds. A flood (`cat /dev/urandom`) costs parsing time, not
  memory.
* **Reading never waits for writing.** russh finishes a write before it reads
  again, so two busy ends can wait for each other. `ssh::stream::Buffered` keeps
  what the network does not take and sends it while russh reads. Input is
  written by a task of its own; a paste goes out in 8 KB pieces and waits while
  more than 32 KB are on their way, which keeps Esc effective.
* **Terminal replies** (cursor position reports, colour queries, `PtyWrite`) go
  from the `Term`'s event listener straight to the backend through a replaceable
  writer, without a round trip through the UI thread.
* **Prompts** (unknown host key, password, passphrase, keyboard-interactive) are
  sent to the UI with a oneshot reply channel; the UI shows one modal at a time.
  Connect timeouts pause while a prompt is open.
* **Generations.** Each connection attempt gets a generation number; events of an
  older attempt are dropped, so a late "closed" cannot clobber a reconnect.
* **Automatic reconnect** (`terminal::reconnect`). The SSH task marks failures of
  the network (`ConnEvent::Interrupted`) before it reports the end; only those
  are retried, by `retry_connections` in the frame loop. A waiting tab counts as
  connecting. The task also compares wall-clock time to notice that the computer
  slept, and then pings the server.
* **The same shell** (`ssh::resume`). Optional: the shell is started with `exec`
  in a tmux of its own (socket `rustermx`) under a name the tab keeps, after a
  short probe for tmux. A retry attaches to it; closing the tab kills it.
* **Local shell** uses alacritty_terminal's own PTY layer (ConPTY on Windows,
  openpty on Linux) and event loop thread.

### 3.3 Terminal widget (Phase 2)
`alacritty_terminal::Term` holds the grid and parses VT100/VT220/xterm sequences
(256 colours, truecolor, alternate screen, mouse modes, bracketed paste,
synchronized updates). `ui::terminal_view` paints only the visible cells:
background runs are merged into rectangles; same-styled ASCII runs become one
galley; wide and fallback-font characters are placed cell by cell so the grid
never shifts. Box-drawing and block characters are drawn as pixel-snapped
geometry (`ui::term_glyphs`) so borders join at any font size. CJK/Hangul/symbol
fonts are loaded from the OS on a background thread the first time such a
character appears (`ui::fonts`).

Input: `terminal::input` encodes keys (xterm modifiers, application cursor mode),
mouse reports (X10 / UTF-8 / SGR) and paste (bracketed when requested). While a
terminal has keyboard focus, plain Ctrl+letter combinations go to the remote
program; only Ctrl+Shift shortcuts, Ctrl+Tab and Ctrl+Plus/Minus/0 stay global.
Copy and paste keys are read from the raw input (`ui::clipboard_ops`), before
egui handles them; Ctrl+C is the interrupt unless the user lets it copy.

### 3.4 Host keys
RustermX keeps its own OpenSSH-format `known_hosts` and also reads the user's
`~/.ssh/known_hosts` (read-only). Unknown keys are confirmed by the user (or
refused under the Strict policy); a **changed key always refuses the
connection**. The user can remove a stale entry from RustermX's own file in one
click; entries in `~/.ssh/known_hosts` are never edited.

### 3.7 WindTerm import (Phase 5)
* `session/importers/windterm.rs` turns a WindTerm `user.sessions` file (or a
  profile folder: newest `default.vN`, plus `user.sessions.d/*`) into
  `ImportItem`s: a `SessionConfig` plus review notes, an unsupported reason,
  duplicate flags and a selection. Nothing is stored until the user confirms;
  the selected sessions then go through `exporter::apply_import` like a
  RustermX backup, which remaps ids and jump hosts.
* Version tolerance: root array, wrapper objects or nested folders (folder
  names become group segments); numbers as strings; `null`s; a few key
  aliases; comments and trailing commas (`importers/json.rs`, used only after
  strict parsing fails, so errors point at the original line).
* Mapped: label, target (`user@host:port`, IPv6), port, protocol (SSH, SFTP,
  FTP, FTPS, Shell → local shell), group, uuid, connection timeout, terminal
  type, key-file paths, jump host (by uuid, label or target), SOCKS5/HTTP
  proxy URLs. Every other non-secret key is kept in
  `extra.windterm_import.fields`.
* Secrets: `session.autoLogin` and any key naming a password, passphrase,
  token, secret or credential is dropped unread and never stored or logged;
  inline key material is dropped too. The session gets `RequiresInput`.

### 3.6 Terminal customization (Phase 4)
* **Fonts** (`ui/fonts.rs`): the terminal draws with its own egui font family
  (`rustermx-terminal`): the chosen font (built-in, an installed monospace font
  found by file name in the OS font folders, or a font file), then the usual
  monospace chain and the lazily loaded CJK/symbol fallbacks. One function
  rebuilds the font definitions, so changing the font and loading fallbacks
  never undo each other. Changing the font re-measures the cell grid and resizes
  the remote PTY; no reconnect.
* **Search** (`terminal/search.rs`): alacritty_terminal's regex search over
  scrollback and screen (wrapped lines and wide characters handled). Plain-text
  queries are escaped; case is explicit (`(?i)` / `(?-i)`). Matches on screen
  are tinted, the current one is solid; the view scrolls to it.
* **Session log** (`terminal/logging.rs`): a shared `SessionLog` handle; the SSH
  task copies received bytes to it before parsing. Escape sequences and control
  characters are stripped by a small state machine, so logs are plain text.
  Only received output is logged (typed passwords are not echoed by servers, so
  they never reach the log). The local shell's PTY is read inside alacritty's
  event loop, so local tabs offer "Save output" instead.
* **Scrollback** changes apply to open terminals (`Term::set_options`).

### 3.5 SFTP and transfers (Phase 3)
* **Same connection.** `ssh::client` opens the `sftp` subsystem on a new
  channel of the tab's authenticated transport (`ConnCommand::OpenSftp`) and
  hands an `Arc<russh_sftp::client::SftpSession>` to the UI
  (`ConnEvent::Sftp`). An SSH tab opens it at connect when "open with SSH" is on
  or the file panel is shown; an SFTP-protocol tab runs without a shell and the
  connection is SFTP only. It never opens a second login.
* **`sftp/mod.rs`** holds path helpers and async remote operations (list,
  canonicalize, mkdir, rename, chmod, recursive delete that removes links rather
  than following them) plus local listing (Windows drive list, hidden attribute).
* **`sftp/transfer.rs`** is the transfer queue. It lives on the UI thread;
  jobs run on the network runtime, at most `max_concurrent_transfers` at once.
  A job records only its tab id and asks for the tab's current SFTP session
  when it starts, so Retry after a reconnect uses the new connection. Progress
  is shared atomics; cancel is checked per 256 KiB chunk; a cancelled file is
  deleted. A file cut off by the connection stays, and the job waits
  (`JobState::Waiting`) until its tab is connected; `sftp/resume.rs` then checks
  that the source is unchanged and the last 64 KB agree before continuing. Folders are walked first (links
  to folders are not followed), then copied parents-first.
* **`ui/file_manager.rs`** draws the two panes and the transfer list. Listing
  and file operations never block the UI: local work runs on the blocking pool,
  remote work as tasks, and results come back on a channel drained each frame;
  stale listings are dropped by request number. Rows are virtualized. The panel
  sits beside or below the terminal (Settings → SFTP) with a draggable divider,
  drawn with plain rects rather than nested panels.

* **`sftp/edit.rs`** (window: `ui/edits_view.rs`) keeps a copy of each edited
  server file in `data/edits/<uuid>/`, watches it for saves and sends it back.
  Size and time on the server are compared first, so a change made there is
  asked about. Copies the server does not have are never deleted.

### 3.5.1 Port forwarding, keys, finished commands
* **`ssh/forward.rs`** runs in its own task beside the shell. It receives the
  whole list of rules (`core/forward.rs`) and opens or closes the difference,
  so saving the session changes live tabs and a reconnect restores them.
  Each connection has its own queue: a program that does not read cannot
  hold up the shell. Remote forwardings only reach the target of a rule.
* **`ssh/keys.rs`** creates Ed25519 keys (never overwriting a file) and adds a
  public key to `authorized_keys` over SFTP, reading it back afterwards.
* **`terminal/finished.rs`** remembers the prompt line when Enter is pressed
  and reports when the cursor waits behind the same prompt again. Nothing is
  changed on the server. `utils/notify.rs` shows the system notification.
* `App::logic` polls connections, transfers and edits, because eframe does not
  draw a minimised window.

### 3.8 FTP and FTPS (Phase 6)
* **Separate module, shared plumbing.** `ftp/` sits beside `ssh/` and does
  not touch it. An FTP tab reuses `TerminalSession` only for connection state,
  prompts and the per-tab secret cache (`attach_task`, no terminal writer); the
  connection task is `ftp::session` (password prompt → login, three attempts,
  then keepalive `NOOP` until Close).
* **`sftp::Remote`** is `Sftp(SftpSession)` or `Ftp(FtpClient)`. The file
  manager, `ConnEvent::Sftp` and the remote operations (`list_remote`,
  `remote_mkdir`, …) take a `Remote`, so the dual-pane browser and the transfer
  queue serve both protocols unchanged. In `transfer.rs` a job opens an `Io`:
  the tab's multiplexed SFTP session, or **a dedicated FTP connection per job**
  (FTP allows one transfer per control connection), closed with `QUIT`.
* **`ftp/mod.rs`** wraps suppaftp (async, rustls with the *ring* provider, its
  own logging compiled out so `USER`/`PASS` can never reach a log). Plain,
  explicit (`AUTH TLS`, then `PBSZ 0`/`PROT P` so data channels are encrypted
  too) and implicit (port 990) FTPS. Passive mode uses EPSV over IPv6 and the
  NAT workaround (the server's control address) over IPv4; active mode is
  available per session. Listings use `MLSD`, falling back to `LIST` (Unix and
  DOS formats). `FtpClient` serializes commands on one control connection and
  reconnects once if the server dropped it.
* **No downgrade.** Explicit FTPS fails with an error if the server refuses
  `AUTH TLS`; it never continues in clear text. Plain FTP is labelled
  "Unencrypted" in the editor and tab header.
* **`ftp/tls.rs`** builds the rustls config: the OS trust store
  (rustls-native-certs) with host-name checking, or, only when the session's
  "Verify server certificate" is off, a verifier that accepts any certificate
  but still checks the handshake signatures. Certificate errors are translated
  to plain language (unknown authority, wrong host name, expired).

### 3.9 Credential storage (Phase 7)
* **Module `security/`** (named `secrets/` in the original plan). A
  `SecretBackend` trait (`get` / `set` / `delete` by account) has two real
  implementations, chosen in Settings › Security (`CredentialStorage`):
  `os_store::OsKeyring` (keyring-core with `windows-native-keyring-store`, or
  the pure-Rust `zbus-secret-service-keyring-store` on Linux, or
  `apple-native-keyring-store` on macOS) and
  `vault::Vault`, RustermX's own master-password vault. "Don't save" is the
  third choice. The OS store is opened on a background thread at startup so a
  slow D-Bus never delays the first frame.
* **Accounts.** A secret is stored as `"{session uuid}/{kind}"` under the
  service `RustermX`; `SecretKind` is `password`, `passphrase` or
  `proxy-password`. `SessionConfig.saved_secrets` records *which* kinds are
  saved (never the values) and keeps `CredentialState::Saved` in step.
  `SessionStore::update` keeps those marks from the stored session, so an
  editor opened before a password was saved cannot erase the mark; duplicates
  start without saved secrets; deleting a session deletes its secrets.
* **Saving is opt-in per prompt.** `PromptKind::Secret.remember` offers a
  "Remember in …" checkbox only when a backend is ready, pre-ticked if the
  secret was saved before. Connection tasks use `security::Slot`: tab memory
  first, then the store (via `spawn_blocking`), else the prompt. A secret is
  written only after it **worked** (login accepted, key decrypted, proxy
  connected); the task then reports `ConnEvent::Credential`, which the UI
  applies to the session list. A saved secret that is refused is kept until a
  working one replaces it (a refusal may be temporary); unticking "Remember"
  deletes it.
* **Vault** (`credentials.vault`, only present once a master password is set).
  A JSON map sealed with **ChaCha20-Poly1305** (from *ring*) under a key
  derived with **Argon2id** (19 MiB, 2 passes, per-file random salt). The
  header (magic, version, KDF cost, salt, nonce) is authenticated as
  associated data, and costs above sane limits are refused, so a crafted file
  can neither weaken the KDF nor exhaust memory. The master password is never
  stored; unlocking derives the key, locking wipes key and entries
  (`Zeroizing`). Writes are atomic. Connecting a session whose secrets are in a
  locked vault first shows the unlock dialog (cancel = connect and be asked).
* **Idle lock.** With a master password set, Settings › Security can lock
  RustermX after N minutes without input: the vault key is wiped and the window
  shows only a lock screen (no terminal can take keyboard input); connections
  keep running underneath.
* **Encrypted export** (`*.rxbackup`): the same sealing with a passphrase
  chosen at export time, containing the normal bundle plus the selected
  sessions' saved secrets. Import detects the signature, asks for the
  passphrase, remaps secrets to the ids the sessions get, and stores them in
  the current backend (or marks the sessions "requires input" if none is
  available). Plain exports refuse a bundle with secrets, and plain imports
  ignore a `secrets` field.

### 3.10 Profiling and resource cleanup (Phase 7)
* **Diagnostics** (status bar › Diagnostics) shows RSS, peak RSS, CPU, frame
  time, time to first frame, open tabs/terminals, connections by protocol,
  running/queued transfers, live network tasks (tokio runtime metrics, without
  starting the runtime) and scrollback lines held; "Copy" puts a text report on
  the clipboard. It samples only while open.
* **`examples/mem_profile.rs`** streams output into N terminals and prints
  memory as it goes, to check that memory levels off at the scrollback limit.
* **Shutdown** cancels transfers (their tasks delete partial files, with a
  bounded 0.8 s grace), closes session logs, sends SSH disconnect / FTP `QUIT`
  and wipes the vault key. Closing a tab already drops its connection, secret
  cache (zeroized) and file manager and cancels its transfers.

### 3.11 Packaging and release (Phase 8)
* **Icons** are generated from the same drawing as the window icon
  (`ui::icon::render`) by `examples/gen_icons.rs` into `assets/icons`
  (`rustermx.ico` with 16–256 px PNG entries; PNGs 16–512 px for the hicolor
  theme), so all icons stay consistent with no design source to maintain.
* **`build.rs`** embeds the icon and version information into `rustermx.exe`
  with `winresource` on Windows targets; it does nothing elsewhere, and a
  missing resource compiler only produces a warning.
* **Windows:** `packaging/windows/package.ps1` stages the exe, docs and
  licences and builds the portable zip (with the `rustermx.portable` marker)
  and, through Inno Setup (`rustermx.iss`), a per-user installer that needs no
  administrator rights (all users on request). Inno Setup was chosen over WiX
  /MSI because a per-user install with upgrade-in-place, Start-menu entries
  and an uninstaller needs one small script and no .NET toolchain; the
  installer is still silent-installable for managed deployment
  (`/VERYSILENT /CURRENTUSER`). The `AppId` GUID must never change.
* **Ubuntu:** `packaging/linux/package.sh` builds a tarball (with a
  per-user / `--system` `install.sh`), a `.deb` (dpkg-deb) and an AppImage
  (appimagetool). The binary links only libc and libgcc: winit and glutin
  load GL, EGL, X11, Wayland and xkbcommon with `dlopen`, so the `.deb`
  lists those packages explicitly and the AppImage bundles nothing but the
  binary. Building on Ubuntu 22.04 makes glibc 2.35 the floor, which covers
  22.04, 24.04 and 26.04.
* **macOS:** `packaging/macos/package.sh` builds both processors, joins them
  with `lipo`, and puts an ad-hoc signed `RustermX.app` into a disk image. It is
  not notarized: that needs a paid Apple developer account. The window keeps the
  system's title bar, OpenGL comes first and Metal is the fallback.
* **CI** (`ci.yml`): fmt, clippy `-D warnings` and tests on Windows Server
  2022, Ubuntu 22.04 and 24.04, and macOS 15. **Release** (`release.yml`, on a `v*` tag):
  checks the tag against `Cargo.toml`, builds all platforms, installs the
  `.deb` on clean Ubuntu 22.04 / 24.04 / 26.04 containers and starts the GUI
  under Xvfb until its first frame, installs / runs / uninstalls the Windows
  installer and checks portable mode, starts the macOS application on Apple
  Silicon and Intel, then attaches everything with
  SHA-256 sums to a **draft** release.
* **Command line:** `--version`, `--help`, `--paths` print and exit before
  any window or file is created; the Windows GUI exe attaches to the parent
  console for them.

## 4. Security architecture

| Concern | Design |
|---|---|
| Passwords / passphrases | Never in `sessions.json`, plain exports or logs. `SessionConfig` stores only `CredentialState` (`NotStored`, `Saved`, `RequiresInput`) and which `SecretKind`s are saved. Saved secrets live in the OS store (Windows Credential Manager, Secret Service, macOS Keychain) or the master-password vault (Argon2id + ChaCha20-Poly1305), keyed by session UUID; see §3.9. With no usable store the user is asked each time; nothing is ever written in plain text. |
| Exports | `build_export` clears saved-secret marks (`Saved` → `RequiresInput`); a plain export contains no secrets and `write_export` refuses one that does. The opt-in encrypted export (`*.rxbackup`) carries them under a passphrase. |
| Host keys | `HostKeyPolicy` defaults to *Ask* (TOFU with explicit prompt); changed keys are always a hard stop with a warning. Own `known_hosts` file under the config dir, OpenSSH format. No "accept all" default. |
| Logging | `tracing` with an explicit rule: no field may carry secrets. Connection logs use `SessionConfig::endpoint()` (user@host:port) only. Secret values are `Zeroizing` buffers; structures that derive `Debug` hold them as `SecretString` (`Debug` prints `***`). Keyring error messages that could carry stored bytes are replaced by fixed text. |
| Protocol downgrade | `Protocol::is_encrypted()`; FTPS sessions fail rather than fall back to plain FTP. Plain FTP shows a persistent "unencrypted" badge. |
| WindTerm, MobaXterm and Termius import | Session fields only; stored or encrypted credentials are neither decrypted nor imported — imported sessions get `RequiresInput`. |

## 5. Persistence

| File | Format | Writer |
|---|---|---|
| `settings.toml` | TOML, every field `#[serde(default)]`, clamped by `sanitize()` | debounced |
| `sessions.json` | `rustermx.sessions` v1 (see FORMATS.md) | on change |
| `snippets.json` | `rustermx.snippets` v1 | on change |
| `data/edits/` | copies of server files being edited | while editing |
| `data/state.json` | `version: 2`: workspace snapshot (tab kinds, order, titles, pinned, hidden-since, per-tab zoom, split), recents, sort, window geometry. Version 1 files (a list of open session ids) still load. No connection or auth state is stored. | debounced + on exit |
| `themes/*.json` | one `TerminalTheme` per file | on save |
| `known_hosts` | OpenSSH format | when the user trusts a host key |

All writes go through `utils::fs::write_atomic` (temp file + rename). A file that
fails to parse is renamed to `*.corrupt-<timestamp>` and the user is told; defaults
are used instead. Unknown JSON fields are preserved (`#[serde(flatten)] extra`) so a
newer RustermX's data survives a round-trip through an older one.

Locations: OS config/data directories (`directories` crate, id `io.RustermX.RustermX`),
or **portable mode** when a file named `rustermx.portable` sits next to the
executable (everything then lives in `./data`).

## 6. UI structure

```
┌ toolbar: sidebar · logo · New ▾ · palette (Ctrl+K) · … · settings ──────────┐
├ sidebar ─────────────┬ tab strip ─────────────────────────────────────────────┤
│ search / sort / +    │ New tab | Session | Settings | Themes   (+ split pane)  │
│ Favorites            │                                                        │
│ Recent               │ active view                                            │
│ Group tree (DnD)     │                                                        │
│ Import · Export      │                                                        │
├──────────────────────┴────────────────────────────────────────────────────────┤
└ status bar: state · sessions · transfers · encoding · memory ────────────────┘
```

* `ui::tokens::Tokens` is the design system: every colour, size, radius and text
  step the UI uses comes from it, rebuilt each frame from the appearance settings
  and the active tab's terminal theme (editor background and accent), so the
  chrome follows a theme change at once. `ui::style` turns the tokens into egui
  visuals only when they change. No other UI file contains a colour literal
  (checked by grep: hex values live only in `tokens.rs`, the theme presets, the
  settings defaults and the app-icon renderer).
* `ui::icons` draws the single vector icon set (16 px, 1.5 stroke) with the
  painter, plus the small OS marks of the session list; `ui::fonts` registers the
  bundled Inter and JetBrains Mono NL faces.
* Theme precedence: hover preview → tab override → session theme → global default.
* Dialogs are `egui::Modal`s driven by a `Dialog` enum; at most one is open.

## 7. Phase plan and how each plugs in

| Phase | Adds | Plugs into |
|---|---|---|
| 1 ✅ | Project, layout, sidebar, session manager, themes, settings, persistence, export/import | — |
| 2 ✅ | `ssh/`, `terminal/`: russh client, auth methods, known_hosts, jump host, proxy, local shell (PTY), terminal widget | `Action::Connect`, `TabKind::Session`, `EventBus` |
| 3 ✅ | `sftp/`: browser panel beside the terminal, transfer queue, drag-and-drop | same connection actor; status bar "Transfers" |
| 4 ✅ | Terminal customization: font family (installed or file), search with next/previous, clear terminal / scrollback, save output, session logging, live scrollback limit; themes, cursor and copy/paste from Phases 1–2. URL detection is deferred (not started) | `TerminalTheme`, `settings.terminal` |
| 5 ✅ | `session/importers/windterm.rs` + `ui/windterm_import.rs` preview | `apply_import`, `SessionConfig.extra` |
| 6 ✅ | `ftp/`: FTP, explicit and implicit FTPS, passive/active, TLS verification; `sftp::Remote` lets the file manager and transfer queue serve FTP | `Protocol::Ftp*`, `FtpOptions`, `ConnEvent::Sftp`, transfer queue |
| 7 ✅ | `security/`: OS credential store, master-password vault, idle lock, encrypted export, "Remember" in prompts; real diagnostics counters, startup timing, memory profile, shutdown cleanup | `CredentialState`, `PromptKind::Secret`, `ConnEvent`, Security settings page |
| 8 ✅ | Release: icons and exe version info (`build.rs`), `--version` / `--help` / `--paths`, Windows installer (Inno Setup) and portable zip, Ubuntu `.deb`, AppImage and tarball, CI on Windows and Ubuntu, release workflow with smoke tests, user guide and changelog | `Cargo.toml` metadata, `packaging/`, `.github/workflows` |
