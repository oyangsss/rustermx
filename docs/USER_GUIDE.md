# RustermX user guide

RustermX is an SSH terminal and SFTP / FTP / FTPS file manager for Windows 10/11,
Ubuntu and macOS. This guide covers installing it and everyday use. Keyboard
shortcuts and more detail are in the README that comes with it.

## 1. Installing

### Windows 10 / 11 (64-bit)

* **Installer** — `rustermx-<version>-windows-x86_64-setup.exe`. Installs for
  your user only, without administrator rights (choose "Install for all users"
  in the first dialog if you want it in Program Files). Adds a Start menu
  entry and, if you tick it, a desktop shortcut. Upgrades install over the
  previous version and keep your sessions.
* **Portable** — `rustermx-<version>-windows-x86_64-portable.zip`. Unzip
  anywhere (a USB stick works) and run `rustermx.exe`. Settings, sessions and
  logs are kept in the `data` folder next to it, because of the
  `rustermx.portable` file in the zip; delete that file to use the normal
  per-user folders instead.

The files are not code-signed yet, so Windows SmartScreen may say
"Windows protected your PC". Check the SHA-256 checksum against
`SHA256SUMS-windows.txt` from the release page, then choose
**More info → Run anyway**.

### Ubuntu 22.04 / 24.04 / 26.04 (x86_64)

* **.deb package** (recommended):
  ```sh
  sudo apt install ./rustermx_<version>_amd64.deb
  ```
  apt installs the few libraries it needs. RustermX then appears in the
  application menu; remove it with `sudo apt remove rustermx`.
* **AppImage** — `RustermX-<version>-x86_64.AppImage`:
  ```sh
  chmod +x RustermX-<version>-x86_64.AppImage
  ./RustermX-<version>-x86_64.AppImage
  ```
  On Ubuntu 22.04 and later AppImages need `libfuse2`
  (`sudo apt install libfuse2`, or `libfuse2t64` on 24.04 and later).
* **Tarball** — `rustermx-<version>-linux-x86_64.tar.gz` contains the binary,
  the icons and a `.desktop` file; `./install.sh` inside it copies them into
  `~/.local`.

Saved passwords use the Secret Service (GNOME Keyring on Ubuntu desktop,
KWallet on KDE). Without one, RustermX asks for passwords each time or can use
its own encrypted vault (section 7).

### macOS 11 or newer (Apple Silicon and Intel)

1. Open `RustermX-<version>-macos-universal.dmg` and drag RustermX to
   **Applications**.
2. Start it. RustermX is not notarized by Apple yet, so macOS says that it could
   not verify it. Compare the checksum with `SHA256SUMS-macos.txt`
   (`shasum -a 256 RustermX-*.dmg`), then open **System Settings › Privacy &
   Security**, scroll down and choose **Open Anyway**. This is needed once per
   version. (On macOS 14 and older: right-click RustermX › **Open**.)

Saved passwords go to the macOS Keychain. After an update macOS may ask whether
RustermX may use its own entries; choose **Always Allow**. macOS may also ask for
access to your local network, which servers there need.

Shortcuts use **Cmd** where this guide says Ctrl, except Ctrl+Tab; full screen is
Ctrl+Cmd+F, and Cmd+Shift+. shows hidden files. In a terminal
Cmd+C and Cmd+V copy and paste, and Ctrl+C interrupts.
To update, drag the new version over the old one; to remove it, move it to the
Trash.

### Where your data is

| | Settings and sessions | Logs, known hosts |
|---|---|---|
| Windows | `%APPDATA%\RustermX\RustermX\config` | `%APPDATA%\RustermX\RustermX\data` |
| Linux | `~/.config/rustermx` | `~/.local/share/rustermx` |
| macOS | `~/Library/Application Support/io.RustermX.RustermX` | the same folder |
| Portable | `data\config` beside the exe | `data\data` beside the exe |

`rustermx --paths` prints the folders this copy of RustermX uses.

Uninstalling does **not** delete these folders or saved passwords, so a
reinstall finds everything again. Delete them yourself to remove all traces;
saved passwords are the "RustermX" entries in Windows Credential Manager, in
"Passwords and Keys" (Seahorse) on Ubuntu, or in Keychain Access on macOS.

### Coming from NexTerm

RustermX was called NexTerm before. On its first start it copies the settings,
sessions, themes, known hosts and vault of NexTerm; the old folders stay as they
were and can be deleted once everything is in place. Passwords in the system's
credential store move to the new name when they are first used. Backups made
with NexTerm (`.nxbackup`, `.json`) can be imported.

A portable copy keeps its data when you put the new program file into the same
folder.

## 2. Your first connection

1. Press **Ctrl+N**, or the **＋** button at the top of the sidebar.
2. Choose the protocol (SSH, SFTP, FTP, FTPS explicit or implicit, or a local
   shell), enter the host, port and user name, and pick how to authenticate.
3. Save. Double-click the session in the sidebar to connect; each connection
   opens in its own tab.

Sessions can be put in groups, tagged, given an operating system (the icon in
the session list; *Auto* guesses it from the name, group, tags and host),
searched (the box above the list, or the command palette with **Ctrl+K**),
duplicated and dragged between groups. A green dot next to a session means it
is connected in a tab; disconnected sessions have none.

### Host keys

The first time you connect to an SSH server RustermX shows its key fingerprint.
Compare it with the one your administrator gave you (on the server:
`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`) and accept it only if it
matches. Accepted keys are remembered (Settings › SSH can instead allow only
hosts already known). If a server's key **changes**, RustermX refuses to
connect: this can mean someone is intercepting the connection, or that the
server was reinstalled. Only after confirming the latter, press **Remove old
key and reconnect** in the tab.

**Unexpected host key** means the server is known by a key of another kind
(such as RSA) but did not present it. This too can be an interception; cancel
unless you know that the server was set up again.

### Authentication

* **Password** — asked when you connect.
* **Private key** — choose the key file (OpenSSH or PEM format; convert PuTTY
  `.ppk` keys with PuTTYgen first); a passphrase is asked if the key has one.
* **SSH agent** — Pageant / the OpenSSH agent on Windows, `ssh-agent` on Linux and macOS.
* **Keyboard-interactive** — for one-time codes and similar prompts.
* **Jump host and proxies** — a session can go through another SSH session
  (jump host) or a SOCKS5 / HTTP proxy, set in the session editor.

**Log in with a key instead of a password:** connect with the password, then
choose **…** › *Log in with a key…*. RustermX creates a key (or uses one you
have), adds its public half to `~/.ssh/authorized_keys` on the server and
switches the session to it. Your password keeps working. *Create SSH key…* in
the command palette only creates one. Existing key files are never overwritten.

### Port forwarding

Session editor › *Port forwarding*:

* **Local** — a port here leads to a host the server can reach. Example: port
  5432 to `localhost:5432` to use the server's database from this computer.
* **Remote** — a port on the server leads to a host this computer can reach.
* **SOCKS proxy** — a proxy here; programs that use it connect from the server.

The arrows in the tab header list the ports and any problem ("port in use").
Ports open on 127.0.0.1, so only this computer can use them; entering
`0.0.0.0` or `*` as the address opens them to the network.

## 3. Terminal

* Copy: select with the mouse, then **Ctrl+Shift+C** or **Ctrl+Insert**.
  Paste: **Ctrl+Shift+V** or **Shift+Insert**. Ctrl+C interrupts the program
  and Ctrl+V goes to it, as in other terminals; *Ctrl+C copies when text is
  selected* and *Ctrl+V pastes* in Settings › Keyboard & clipboard change that.
  The keys can be changed there too.
* Before several lines are pasted into a program that would run each one as it
  arrives, RustermX shows them and asks. It also asks before pasting more than
  5 KB. A large paste shows its progress; **Esc** stops it (what was already
  sent cannot be taken back).
* **Right-click** opens a menu with copy, paste, find, clear, split, theme and
  font. On a link, path or IP address it can also open or copy that. Set
  *Right-click action* to paste directly instead.
* Double-click selects a word, path or address, triple-click a line,
  **Alt+drag** a block. **Ctrl+click** opens a link.
* Scroll back with the mouse wheel or **Shift+PgUp**. How many lines are kept
  is set in Settings › Terminal; the setting shows how much memory a full
  terminal uses at that length.
* Find in the output: **Ctrl+Shift+F**.
* The **…** menu in the tab header can clear the screen, save the output to
  a text file or record a session log.
* **Theme:** **…** › *Terminal theme* changes the theme of every tab (saved).
  Choose *This session* at the top of the menu to keep a theme for one
  session, or *This tab* for this tab only until it closes. *Follow
  interface* uses RustermX Dark or Light to match the interface.
* **Font:** **…** › *Font* (or Settings › Terminal) lists the bundled fonts in
  their own face, then the monospace fonts installed on the computer. Hover
  to preview, click to apply, Esc to keep the current one. Size, line height,
  letter spacing, weight and ligatures are in Settings › Terminal; a session
  can have its own font and size (*This session*, or the session editor).
  Changes apply to open terminals at once, without reconnecting.
* **Zoom:** hold **Ctrl** and turn the mouse wheel over a terminal, or press
  **Ctrl+=** / **Ctrl+-** (**Ctrl+0** resets); the **− 14 px + ⟲** buttons in
  the tab header do the same. Zoom changes only that tab unless Settings ›
  Terminal › *Zoom applies to* is set to every tab. The range (8–32 px by
  default), the step and which inputs zoom are set there too. Zooming never
  reconnects: the remote program is told the new size, and scrollback is kept.

* **Lost connections:** when the network drops an SSH or SFTP tab, it connects
  again by itself. *Stop* in the bar above the terminal ends the attempts;
  Settings › SSH › *Reconnect automatically* turns them off. A server that
  stops answering is given about 10 minutes first: the terminal stands still
  and goes on when the network is back.
* **The same shell after a VPN drop:** Windows ends all connections of a VPN the
  moment it disconnects (Linux keeps them), and a reconnect then starts a new
  shell. Turn on Settings › SSH › *Come back to the same shell* to return to the
  old one with its programs still running; the session editor has the same
  choice per session. The server needs `tmux` (`sudo apt install tmux`); your
  own tmux sessions and settings are not touched. Very fast output may skip
  lines in the scrollback. Closing the tab or RustermX ends the shell, but not
  while the connection is lost: such a shell stays on the server, where
  `tmux -L rustermx ls` lists it and `tmux -L rustermx kill-server` ends it.
* **Snippets** are commands you use often: command palette › *Snippets*, or
  right-click in the terminal. `{{service=nginx}}` in a command asks for
  "service", with nginx filled in. A snippet is only inserted unless it is set
  to run at once. Don't put passwords in them: the file is not encrypted.
* **Finished commands:** a command that ran for 10 s or more in a tab you are
  not looking at puts a dot on the tab and shows a message, or a system
  notification when RustermX is in the background (Settings › Terminal).
  Commands inside `tmux` or `screen` are not noticed.

### Tabs, hidden tabs and split view

* **New tab** (**+**, Ctrl+Shift+T) opens an empty page. From there choose a
  local terminal, a saved session, a new SSH session or *Quick connect*
  (`user@host:port`, saved in the "Quick connect" group, never with a
  password). Nothing connects until you choose. Settings › General › *New tab
  opens* can make it open a local shell instead.
* **Right-click a tab** for: Reconnect, Rename, Duplicate (a second,
  independent connection), Pin, Hide, Move to split view, Copy connection
  details, Close, Close other tabs and Close tabs to the right. Closing several
  tabs asks first when any of them is connected. Double-click a tab to rename
  it; middle-click closes it. Drag tabs to reorder them (pinned tabs stay at
  the front); dropping a tab on the right or bottom third of the work area
  shows it in a split pane.
* **Hide** a tab to get it out of the way without disconnecting: its programs
  keep running and its scrollback is kept. **View › Tabs › Manage hidden
  tabs** lists hidden tabs with their host, user, protocol, status and when
  they were hidden, and restores or closes one or several at once.
* With many tabs, the chevron at the end of the tab bar lists every tab. The
  **command palette** (Ctrl+K or Ctrl+Shift+P, or the search box in the
  toolbar) finds tabs, saved sessions, commands and themes.
* **Split view** (View › Workspace, or the toolbar's *Split*): two panes side
  by side or stacked, each with its own tab and connection. Drag the bar
  between them to resize (double-click resets it); each pane has a maximize
  and a close button. Closing a pane keeps its tab open.
* **View › Panels** shows or hides the session explorer, toolbar, tab bar,
  SFTP file manager, transfer queue and status bar. Layout, tab order, pinned
  and hidden tabs and per-tab zoom are remembered when *On startup* is set to
  restore tabs; restored tabs are not reconnected until you connect them.

## 4. File manager (SFTP, FTP, FTPS)

An SSH tab can show a file panel (**Ctrl+Shift+E**; closed by default, or
always open with Settings › SFTP › *Open the file panel with every SSH
session*). A flat **Local | Remote** switch picks the side; Settings ›
Appearance › *Dual-pane file panel* shows both side by side instead. Click a
folder in the path to go there, or click the empty space after it (Ctrl+L)
to type a path. SFTP and FTP sessions open directly as a file panel.

* Transfer files by double-clicking, with **Ctrl+Enter**, by dragging between
  the panes (in the single-pane layout, drop rows on the other side's switch
  button), or by dropping files from Explorer / Files onto the window.
* The transfer queue at the bottom shows progress and speed and can cancel
  or retry each transfer. Several run at once (Settings › SFTP › Concurrent
  transfers). Cancelled downloads delete their partial file.
* A transfer that loses its connection waits and continues where it stopped
  once the tab is connected again. After closing RustermX it starts over.
* **Edit a file on the server:** F4 or right-click › *Edit*. It opens in
  Notepad on Windows or the system's editor on Linux (Settings › SFTP ›
  *Editor for server files*), and every save is sent to the server. If the file
  changed there meanwhile, RustermX asks which one to keep. *Editing N* in the
  status bar lists these files; versions that could not be sent are kept.
* Right-click for rename, delete, new folder, permissions (SFTP) and copy path.

**FTP is unencrypted**: the password and files travel in clear text. Prefer
SFTP or FTPS. FTPS checks the server's certificate; turning that check off
(per session) keeps the connection encrypted but no longer proves who the
server is, and the tab then says "TLS (not verified)".

## 5. Importing from MobaXterm, Termius, WindTerm and backups

Sidebar → **📥 Import** shows a preview where you choose what to import, and marks
duplicates. Passwords of other programs are never imported; those sessions ask on
first connect.

* **Backup or session file…** — a RustermX backup or any of the files below; the
  format is recognised from the content.
* **MobaXterm…** — `MobaXterm.ini` (the dialog opens its usual folder) or a file
  you exported in MobaXterm: right-click *User sessions* › *Export all sessions to
  file*. Folders, key files, gateways and proxies come over.
* **Termius (CSV)…** — Termius cannot export its hosts to a file itself. Make a
  CSV with the columns
  `Groups,Label,Tags,Hostname/IP,Protocol,Port,Username,Password`, by hand or
  with an export tool you trust. Only `Hostname/IP` is required.
* **WindTerm folder…** — WindTerm's program or profile folder.

*OpenSSH config* in the same menu reads `~/.ssh/config`, with the same preview.
It lists what could not be taken over, such as `ProxyCommand`.

## 6. Exporting and moving to another computer

Sidebar → **Export** saves the selected sessions:

* **Plain `.json`** — sessions only, never passwords. Safe to share.
* **Encrypted `.rxbackup`** — tick "Encrypt with a passphrase and include saved
  passwords". Import it on the other computer and enter the passphrase; the
  passwords go into that computer's password store. Choose a passphrase of at
  least 8 characters; it cannot be recovered.

## 7. Saved passwords and the master password

When RustermX asks for a password, passphrase or proxy password, tick
**Remember** to save it once it has worked. Settings › Security chooses where:

* **OS credential store** (default) — Windows Credential Manager, the Linux
  Secret Service or the macOS Keychain.
* **RustermX vault** — an encrypted file protected by a master password you set
  in Settings › Security. RustermX asks for it once per start, before the first
  connection that needs a saved password. You can also lock RustermX
  automatically after some idle minutes, or immediately with **Lock now**.
  **If you forget the master password, the saved passwords are lost** (your
  sessions are not); remove the vault and save them again.
* **Don't save** — always ask.

To forget a session's passwords: open the session editor → **Forget saved
passwords**. Settings › Security › **Forget all** clears every one (needed
before switching to another store).

### Locking RustermX

Click the lock in the title bar, press **Ctrl+Shift+L**, or use File › Lock.
The window then shows only the lock screen until the master password is
entered (without a master password, Lock offers to set one). Connections
and transfers keep running and their output is kept; nothing typed reaches
a terminal. After five wrong passwords RustermX waits 5, 15, then 30 seconds
between attempts. Settings › Security can lock automatically after idle
minutes, when the computer locks or sleeps, when the window is minimised, or
every time RustermX starts, and (on Windows) hide the window from screenshots
and screen sharing.

## 8. Settings worth knowing

* **Appearance** — the whole window follows the terminal theme by default
  (or stays dark or light), terminal theme with live preview, accent
  colour (taken from the terminal theme by default), interface scale and text
  size, *Compact mono UI* (the whole interface in the monospace face),
  *Reduce animations*, *Show user@host under each session*, *Dual-pane file
  panel*. The interface colours follow the active tab's terminal theme as
  soon as it changes.
* **Terminal** — font (bundled JetBrains Mono by default), size, scrollback
  length, colour theme, timestamp / line-number gutter.
* **Keyboard & clipboard** — copy and paste keys, what Ctrl+C, Ctrl+V and a
  right-click do, copy on select, word separators, questions before pasting.
* **SSH** — keepalive interval, connection timeout, unknown host keys (ask, or
  only connect to known hosts).
* **SFTP** — default folders, concurrent transfers, overwrite and delete
  confirmations.
* **Security** — password storage, master password, idle lock.
* **Diagnostics** (the activity icon in the toolbar) — current and peak memory, CPU,
  open tabs, connections, transfers and background tasks. **Copy** puts the report
  on the clipboard for a bug report; it contains no passwords or host keys.

## 9. Troubleshooting

* **"Connection refused" / timeouts** — check host and port, and that a
  firewall or VPN allows it. Proxies and jump hosts are per session.
* **"Host key changed"** — see Host keys above. Do not press "Remove old key"
  unless you know why it changed.
* **Authentication fails with a saved password** — RustermX asks again with
  Remember ticked; the new password replaces the saved one.
* **Passive FTP hangs on listings** — the server's passive ports are probably
  blocked; ask its administrator, or try active mode in the session.
* **Blank or faulty window on Windows** — set the environment variable
  `RUSTERMX_RENDERER` to `directx`, or to `software` to draw without the graphics
  card. Without it RustermX uses OpenGL, and DirectX 12 where that is missing.
* **Blank or faulty window on macOS** — start it from the Terminal with
  `RUSTERMX_RENDERER=metal /Applications/RustermX.app/Contents/MacOS/rustermx`.
* **Blank or flickering window on Linux** — RustermX needs OpenGL 2.0 or newer.
  On a VM or remote desktop install Mesa (`sudo apt install libgl1-mesa-dri`).
* **Detailed log** — start RustermX from a terminal with `RUSTERMX_LOG=debug`
  (Windows PowerShell: `$env:RUSTERMX_LOG="debug"; rustermx`). Logs never
  contain passwords, passphrases, keys or tokens.
