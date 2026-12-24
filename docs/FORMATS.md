# RustermX file formats

All JSON formats carry a `format` name and an integer `version`. Readers accept
any version up to their own and refuse newer ones with a clear message. Unknown
fields are kept and written back unchanged. Entries that fail to decode are
skipped individually and reported, rather than failing the whole file.

Files whose `format` starts with `nexterm.` (the application's old name) are read
as well; new ones are written as `rustermx.…`.

## `sessions.json` — `rustermx.sessions` v1

```json
{
  "format": "rustermx.sessions",
  "version": 1,
  "groups": ["Production", "Production/Databases"],
  "sessions": [
    {
      "id": "0b0f…-uuid",
      "name": "Postgres primary",
      "protocol": "ssh",
      "host": "db1.internal.example",
      "port": 2222,
      "username": "postgres",
      "auth": "public_key",
      "private_key_path": "C:/Users/me/.ssh/id_ed25519",
      "credential": "not_stored",
      "group": "Production/Databases",
      "favorite": true,
      "tags": ["db"],
      "jump_host": null,
      "theme": null
    }
  ]
}
```

* `protocol`: `ssh`, `sftp`, `ftp`, `ftps_explicit`, `ftps_implicit`, `local_shell`.
* `auth`: `password`, `public_key`, `agent`, `keyboard_interactive`.
* `credential`: `not_stored`, `os_keyring`, `requires_input`. **Never a secret.**
* A missing `port` means the protocol default (22, 21 or 990).
* `group` is a `/`-separated path; `groups` lists explicitly created (possibly empty) groups.
* A bare JSON array of sessions is also accepted.
* Further optional fields: `proxy`, `connect_timeout_secs`, `keepalive_secs`,
  `resume_shell` (bool), `startup_command`, `remote_directory`, `local_directory`, `terminal_type`, `notes`,
  `ftp { passive, verify_tls }`, `created_at`, `last_connected_at`.
* `forwards`: port forwardings, each `{ "kind": "local", "bind": "127.0.0.1",
  "listen_port": 5432, "host": "localhost", "port": 5432, "enabled": true }`.
  `kind` is `local`, `remote` or `dynamic` (SOCKS5; `host` and `port` unused).

## `snippets.json` — `rustermx.snippets` v1

```json
{
  "format": "rustermx.snippets",
  "version": 1,
  "snippets": [
    { "id": "…uuid", "name": "Restart", "command": "systemctl restart {{service=nginx}}", "run": false }
  ]
}
```

`run` presses Enter after the text. Not included in exports. Not encrypted.

## Export / backup — `rustermx.export` v1

```json
{
  "format": "rustermx.export",
  "version": 1,
  "app_version": "0.1.0",
  "exported_at": 1797770000,
  "sessions": [ … same objects as above … ],
  "groups": [ … ],
  "themes": [ … custom TerminalTheme objects … ],
  "settings": { … optional, same shape as settings.toml … }
}
```

Credentials saved in the OS keyring are exported as `requires_input`. On import,
session ids are regenerated when they collide, jump-host references are remapped,
duplicates (same protocol/host/port/user) can be skipped, and the target group can
be chosen.

## Theme — `themes/<id>.json`

```json
{
  "id": "custom-ocean",
  "name": "Ocean",
  "background": "#0b1622", "foreground": "#c8d3df",
  "cursor": "#ffcc66", "selection_background": "#1f3a52",
  "ansi": ["#000000", "…16 colors…"]
}
```

Optional: `author`, `cursor_text`, `selection_foreground`. Aliases `bg`, `fg`, `cursor_color`, `selection`/`selection_bg`, `selection_fg`, `palette`/`colors` are accepted on import.

## `settings.toml`

Sections `general`, `terminal`, `ssh`, `sftp`, `ftp`, `appearance`, `security`,
`performance`. Every key is optional; out-of-range values are clamped on load.
