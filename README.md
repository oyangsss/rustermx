# RustermX

[![Made with Rust](https://img.shields.io/badge/made%20with-Rust-b7410e?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![CI](https://github.com/oyangsss/rustermx/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/oyangsss/rustermx/actions/workflows/ci.yml)
[![Licence: MIT or Apache-2.0](https://img.shields.io/badge/licence-MIT%20or%20Apache--2.0-blue)](#license)

A lightweight SSH terminal and SFTP / FTP / FTPS file manager for Windows,
Ubuntu and macOS, **written natively in Rust**. No Electron, no browser engine inside, no
account, no telemetry.

![An SSH session](docs/screenshots/readme/terminal.png)

> **Beta.** RustermX is tested on Windows 11 and Ubuntu 26.04, but not yet
> by many people. The macOS version is new and has only been tested by automated
> tests. Keep another way into servers you depend on, and please
> [report problems](https://github.com/oyangsss/rustermx/issues). Security
> problems: see [SECURITY.md](SECURITY.md).

| Files next to the terminal | Light interface |
|---|---|
| ![File panel](docs/screenshots/readme/files.png) | ![Light interface](docs/screenshots/readme/light.png) |

## What it does

* **SSH**: password, key, agent and keyboard-interactive login, jump hosts,
  SOCKS5 / HTTP proxies, host key verification, automatic reconnect
  (also to the same shell, with tmux on the server).
* **Port forwarding**: local, remote and SOCKS5 (`-L`, `-R`, `-D`).
* **Files**: SFTP, FTP and FTPS in two panes, with a transfer queue that
  continues interrupted transfers, and editing of server files in your editor.
* **Tabs** with split view, saved sessions in groups, snippets, a command
  palette, search, themes, session logs, and local shells.
* **Passwords** in Windows Credential Manager, the Linux keyring, the macOS
  Keychain, or a vault with a master password; only if you ask for it.
* **Import** from MobaXterm, Termius (CSV), WindTerm and `~/.ssh/config`;
  encrypted backups.

Not there yet: code-signed packages, X11 forwarding, Telnet and
serial connections.

## Built with Rust

RustermX is one native program, compiled from Rust. The window is drawn with
[egui](https://github.com/emilk/egui) on OpenGL, or on DirectX 12 where Windows
has no usable OpenGL (Metal on macOS). No JavaScript, Java, .NET or Visual C++ runtime has to be
installed.

| Part | Library |
|---|---|
| Interface | [egui / eframe](https://github.com/emilk/egui) |
| SSH and SFTP | [russh](https://github.com/Eugeny/russh), [russh-sftp](https://github.com/AspectUnk/russh-sftp) |
| Terminal emulation | [alacritty_terminal](https://github.com/alacritty/alacritty) |
| FTP and FTPS | [suppaftp](https://github.com/veeso/suppaftp), [rustls](https://github.com/rustls/rustls) |
| Networking | [tokio](https://github.com/tokio-rs/tokio) |

## Install

| Platform | Package |
|---|---|
| Windows 10 (1809 or newer), 11, Server 2019 or newer, x64 | `rustermx-<version>-windows-x86_64-setup.exe` (per-user installer, no admin rights) or `…-portable.zip` |
| Ubuntu 22.04 / 24.04 / 26.04 | `sudo apt install ./rustermx_<version>_amd64.deb`, or `RustermX-<version>-x86_64.AppImage`, or the `.tar.gz` with `install.sh` |
| macOS 11 or newer, Apple Silicon and Intel | `RustermX-<version>-macos-universal.dmg` |

The packages are on the [releases page](https://github.com/oyangsss/rustermx/releases),
with checksums in `SHA256SUMS-*.txt`. They are not code-signed yet, so Windows
SmartScreen warns about the installer (*More info* › *Run anyway*) and macOS
blocks the first start (*System Settings › Privacy & Security › Open Anyway*). Compare the
checksum first.
Installing, first steps and troubleshooting: [docs/USER_GUIDE.md](docs/USER_GUIDE.md).

```text
rustermx --version   # print the version
rustermx --paths     # where settings, sessions and logs are stored
rustermx --help
```

## Build

Requirements: Rust 1.95 or newer (stable).

* **Windows 10/11:** MSVC build tools ("Desktop development with C++" or the
  VCTools workload).
* **Ubuntu 22.04 / 24.04 / 26.04:**
  ```sh
  sudo apt install build-essential pkg-config libxkbcommon-dev libgl1-mesa-dev \
       libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev
  ```
* **macOS 11 or newer:** the Xcode command line tools (`xcode-select --install`).

```sh
cargo run                 # debug build
cargo build --release     # target/release/rustermx(.exe)
cargo test                # unit + integration tests
cargo fmt --check && cargo clippy --all-targets -- -D warnings
cargo test --test os_credential_store -- --ignored   # writes to the real OS keyring
cargo run --release --example mem_profile           # terminal memory profile
```

### Release packages

```sh
# Windows (PowerShell): portable zip + installer in dist\ (installer needs
# Inno Setup 6: winget install JRSoftware.InnoSetup)
powershell -ExecutionPolicy Bypass -File packaging\windows\package.ps1

# Ubuntu, on 22.04 for the widest compatibility
sudo sh packaging/linux/build-deps.sh
bash packaging/linux/package.sh          # tarball + .deb (+ AppImage if appimagetool is found)

# macOS: disk image for Apple Silicon and Intel
rustup target add aarch64-apple-darwin x86_64-apple-darwin
bash packaging/macos/package.sh
```

`cargo run --example gen_icons` regenerates `assets/icons` from the icon
drawing in `src/ui/icon.rs`. CI (`.github/workflows/ci.yml`) runs fmt, clippy
and the tests on Windows, Ubuntu and macOS; pushing a tag `vX.Y.Z` runs
`release.yml`, which builds, smoke-tests and drafts a GitHub release.

## Data locations

| OS | Config | Data |
|---|---|---|
| Windows | `%APPDATA%\RustermX\RustermX\config` | `%APPDATA%\RustermX\RustermX\data` |
| Linux | `~/.config/rustermx` | `~/.local/share/rustermx` |
| macOS | `~/Library/Application Support/io.RustermX.RustermX` | the same folder |

RustermX was called NexTerm before. On its first start it copies the settings,
sessions, themes, known hosts and vault of NexTerm; the old folders stay as they
were and can be deleted once everything is in place. Passwords in the system's
credential store move to the new name when they are first used. Backups made
with NexTerm (`.nxbackup`, `.json`) can be imported.

**Portable mode:** put an empty file named `rustermx.portable` next to the
executable; all files then live in a `data` folder beside it.

Logging: set `RUSTERMX_LOG` (for example `RUSTERMX_LOG=debug`). Logs never contain
passwords, keys, passphrases or tokens.

## Keyboard shortcuts

On macOS use **Cmd** instead of Ctrl, except Ctrl+Tab. There Cmd+C and Cmd+V copy
and paste in the terminal, Ctrl+letter always goes to the remote program, full
screen is Ctrl+Cmd+F, hidden files are Cmd+Shift+., and Option types special
characters unless *Option is the Meta key* is on in Settings › Keyboard & clipboard.

| Keys | Action |
|---|---|
| Ctrl+N | New SSH session |
| Ctrl+K | Command palette: go to a tab or saved session, run a command, try a theme |
| Ctrl+Shift+T | New tab (an empty page: local terminal, saved session or quick connect; nothing connects by itself) |
| Ctrl+Shift+W (Ctrl+W outside a terminal) | Close tab |
| Ctrl+Shift+R | Reopen the last closed tab (connects again) |
| Ctrl+Shift+D | Duplicate tab (a new, independent connection) |
| Ctrl+Shift+H | Hide tab (it stays connected; View › Tabs shows it again) |
| Ctrl+Shift+P | Command palette (same as Ctrl+K) |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+1 … Ctrl+8, Ctrl+9 (outside a terminal) | Go to tab 1 … 8, last tab |
| Ctrl+Shift+O | Focus the other split pane |
| F11 | Full screen |
| Ctrl+B | Toggle sidebar |
| Ctrl+, | Settings |
| Ctrl+= / Ctrl+- / Ctrl+0, Ctrl+mouse wheel | Terminal zoom in / out / reset (per tab by default) |
| Ctrl+Shift+E | Show / hide the file panel of an SSH tab (closed by default) |
| Ctrl+L (file panel focused) | Type a path instead of clicking the breadcrumb |
| Ctrl+Shift+F (Ctrl+F outside a terminal) | Find in terminal output; Enter = older match, Shift+Enter = newer, Esc closes |

Inside a focused terminal, plain Ctrl+letter keys (Ctrl+K, Ctrl+N, Ctrl+B…) go to
the remote program. Terminal keys:

| Keys | Action |
|---|---|
| Ctrl+C | Interrupt (can also copy when text is selected: Settings › Keyboard & clipboard) |
| Ctrl+Shift+C, Ctrl+Insert | Copy (configurable) |
| Ctrl+Shift+V, Shift+Insert | Paste, bracketed when the program asks for it (configurable); Esc stops a large paste |
| Right click | Menu, or paste (configurable) |
| Ctrl+click | Open a link |
| Alt+drag | Select a block |
| Shift+PgUp / Shift+PgDn, Shift+Home / Shift+End | Scroll back / return |
| Double / triple click | Select word / line (Shift overrides mouse reporting) |

The "⋯" menu in a terminal tab's header has Find, the tab's terminal theme,
Clear terminal, Clear scrollback, Save output (scrollback and screen as text)
and Start / stop session log (SSH output written to a file as plain text while
it arrives). The terminal font is the bundled JetBrains Mono (no-ligature
build) by default; it can also be egui's built-in font, an installed monospace
font (Cascadia Mono, Consolas, DejaVu Sans Mono, Ubuntu Mono, Iosevka, Fira
Code, …) or a font file, in Settings → Terminal. View › Terminal adds an
optional timestamp or line-number gutter.

File manager keys (click a pane first):

| Keys | Action |
|---|---|
| Enter / double click | Open folder, or transfer a file |
| Ctrl+Enter | Upload / download the selection |
| Backspace | Up one folder |
| F5, Ctrl+R | Refresh |
| F2 | Rename |
| F7 | New folder |
| Delete | Delete (asks first, by default) |
| Ctrl+A, Shift+arrows, Ctrl+click | Select |
| Ctrl+H | Show / hide hidden files |

Drag rows from one pane to the other to transfer them, or drop files from
Explorer / your file manager onto the window to upload them to the remote folder.

## FTP and FTPS

New session → protocol **FTP (unencrypted)**, **FTPS — explicit TLS** (port 21,
`AUTH TLS`) or **FTPS — implicit TLS** (port 990). An FTP tab is a full-width
file manager with the same transfers, drag-and-drop and context menu as SFTP.
The password is asked for when you connect (empty user name = anonymous).

* **Passive** mode is the default (Settings → FTP / FTPS, or per session);
  **active** mode is available but usually fails behind NAT or a firewall.
* FTPS verifies the server certificate against the system trust store and the
  host name. Turning verification off (per session) keeps the connection
  encrypted but no longer proves who the server is; the tab header then shows
  "TLS (not verified)".
* Explicit FTPS never falls back to plain FTP: if the server refuses TLS the
  connection fails. Plain FTP sessions are marked "Unencrypted".
* Each transfer opens its own FTP connection, so several can run at once (up to
  the limit in Settings → SFTP).

## Importing from MobaXterm

Sidebar › **Import** › **MobaXterm…** reads `MobaXterm.ini` (installed version:
`%APPDATA%\MobaXterm`; portable version: beside the program) or a file exported
with *Export all sessions* (`.mxtsessions`) or of one session (`.moba`). SSH,
SFTP, FTP, WSL and shell sessions come over with their folders, user, port, key
file, start command, SSH gateways (as jump hosts) and proxy. Telnet, RDP, VNC and
other types are listed as unsupported.

**Passwords stored in MobaXterm are not imported.** MobaXterm does not document
its session format; the field positions come from public descriptions of it.

## Importing from Termius

Termius has no function to export its hosts to a file, and keeps them encrypted
on the computer; RustermX does not try to break that. Sidebar › **Import** ›
**Termius (CSV)…** reads a list with the columns of Termius's own CSV template:

```text
Groups,Label,Tags,Hostname/IP,Protocol,Port,Username,Password
Production/Web,web-01,nginx,203.0.113.10,ssh,22,deploy,
```

Write it by hand or in a spreadsheet, or use the file of a Termius export tool;
if such a tool writes an SSH configuration, use **OpenSSH config** or **Backup or
session file…** instead. Only `Hostname/IP` is required. Passwords and keys in the
file are not imported; delete the file afterwards if it contains any.

Both imports show the preview described below for WindTerm.

## Importing from WindTerm

Sidebar → **📥 Import**:

* **Backup or session file…** — pick a RustermX backup or WindTerm's
  `user.sessions`; the format is detected from the content.
* **WindTerm folder…** — pick WindTerm's folder, its `profiles` folder or a
  `default.vN` profile; the newest profile's `terminal/user.sessions` is used,
  plus any files in `user.sessions.d`.

The preview counts supported, to-review, duplicate and unsupported records,
lists them by group with checkboxes, and lets you edit a record (name,
protocol, host, port, user, group) before importing. Duplicates of saved
sessions start unticked. Telnet, serial and raw records can be imported only by
choosing a protocol RustermX supports. WindTerm settings RustermX has no field for
are kept with the session as `windterm_import` metadata.

**Passwords and WindTerm saved logins (`session.autoLogin`) are never
imported or decrypted.** Such sessions are marked "credentials required" and
ask on first connect. WindTerm does not publish its session format; the
importer was built from the key names used in WindTerm's issue tracker and has
been tested with synthetic files only, not real exports from several WindTerm
versions, so full compatibility is not claimed.

## Saved passwords

A password, key passphrase or proxy password is saved only when you tick
**Remember** in its prompt, and only after it has worked. Settings › Security
chooses where it goes:

* **OS credential store** (default): Windows Credential Manager, or the Secret
  Service on Linux (GNOME Keyring, KWallet). If no Secret Service is running,
  Settings says so and RustermX keeps asking instead.
* **RustermX vault**: a file in the config folder encrypted with a master
  password (Argon2id + ChaCha20-Poly1305). Useful in portable mode or without
  a keyring. The master password is never stored and cannot be recovered.
  With a master password set, RustermX can also **lock when idle**.
* **Don't save**: always ask.

The session editor shows which secrets a session has saved and can forget
them; deleting a session deletes them too.

**Moving to another machine:** Export › "Encrypt with a passphrase and include
saved passwords" writes a `.rxbackup` file. Importing it asks for the
passphrase and puts the passwords into the new machine's store. A plain
`.json` export never contains secrets.

## Security

Reporting a vulnerability: [SECURITY.md](SECURITY.md).

* No password, passphrase or key is ever written to disk in plain text.
  Sessions only record which secrets are saved and where (`saved`,
  `not_stored`, `requires_input`); the secrets are in the OS store or the
  encrypted vault.
* Plain exports contain no secrets; encrypted exports need a passphrase.
* SSH host keys are verified. Unknown keys need your confirmation (or are
  refused under the Strict policy); a changed key always refuses the connection,
  and a known server that shows up with a key of another kind causes a warning.
* File names sent by a server cannot lead a download out of the chosen folder.
* Passwords and passphrases typed at a prompt stay in memory for the tab (so
  Reconnect does not ask again) and are wiped when the tab closes.
* FTPS certificates are verified by default; explicit FTPS never downgrades to
  plain FTP. FTP commands (including `PASS`) are never logged.

## Trying it without a server

`cargo run --example dev_ssh_server` starts a demo SSH server on 127.0.0.1:2222
(user `tester`, password `secret`, throwaway test keys). Its pretend shell has
commands for colours, Unicode, scrollback, the alternate screen, resize and
mouse reporting. It also serves SFTP from a demo folder (`rustermx-dev-sftp` in
the temp folder, or `cargo run --example dev_ssh_server -- 2222 <folder>`). It
listens on loopback only and is not a real shell.

`cargo run --example dev_ftp_server` starts an FTP server with explicit FTPS on
127.0.0.1:2121 (user `tester`, password `secret`), serving `rustermx-dev-ftp` in
the temp folder. Its certificate comes from a CA generated at start, so an FTPS
session shows the "unknown authority" error until you turn off certificate
verification for it.

## Documentation

* [User guide](docs/USER_GUIDE.md)
* [Changelog](CHANGELOG.md)
* [Architecture](docs/ARCHITECTURE.md)
* [File formats](docs/FORMATS.md)

## License

RustermX is licensed under either of the [MIT license](LICENSE-MIT) or the
[Apache License 2.0](LICENSE-APACHE), at your option. The libraries and fonts it
includes are listed in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt)
(`cargo run --example gen_notices` after changing dependencies).
