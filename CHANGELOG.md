# Changelog

All notable changes to NexTerm are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/).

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
