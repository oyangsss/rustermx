# Security policy

## Reporting a vulnerability

Please do not open a public issue. Use **Report a vulnerability** on the
[Security page](https://github.com/oyangsss/rustermx/security) of the
repository; only the maintainer can read it.

Helpful: the version (`rustermx --version`), the operating system, what an
attacker needs (a hostile server, someone on the network, another user on the
same computer…) and steps to reproduce. Never include real passwords, private
keys or server addresses.

RustermX is maintained by one person. Expect a first answer
within about a week. Fixes are published as a new version and named in the
[changelog](CHANGELOG.md); you are credited if you wish.

## Supported versions

Only the newest version gets fixes while RustermX is in beta (0.x).

## What RustermX promises

A way around any of these is a vulnerability:

* Host keys are verified. An unknown key is used only after you accept it, a
  changed key is refused, and a key of an unexpected kind is pointed out.
* Passwords, passphrases and private keys are never written to disk
  unencrypted, never logged, and never part of a plain export.
* Explicit FTPS never falls back to unencrypted FTP, and certificates are
  verified unless you turn that off for a session.
* A server cannot write files outside the folder you download to, read the
  clipboard, open web addresses by itself, or open connections through ports
  you did not forward.
* Forwarded ports listen on this computer only, unless you enter another
  address.

## Known limits

* Software running as your user, or an administrator, can read what RustermX
  can: its memory and, while you are logged in, the system's credential store.
* While you work in a tab, programs on its server can **set** the clipboard
  (OSC 52). Look at what you paste.
* Plain FTP sends passwords and files unencrypted. Such sessions are marked.
* Locking RustermX protects its window, not the computer.
* The packages are not code-signed yet; compare the published checksums.
* No outside party has audited the code.
