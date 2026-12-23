#!/bin/sh
# Installs RustermX from this tarball for the current user (~/.local), or
# system-wide with --system (/usr/local, needs sudo). --uninstall removes it.
# Your settings (~/.config/rustermx) and saved passwords are never touched.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
prefix="${HOME}/.local"
mode=install
for arg in "$@"; do
    case "$arg" in
        --system) prefix=/usr/local ;;
        --uninstall) mode=uninstall ;;
        -h|--help) echo "usage: $0 [--system] [--uninstall]"; exit 0 ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done
bin="$prefix/bin/rustermx"
apps="$prefix/share/applications/rustermx.desktop"
icons="$prefix/share/icons/hicolor"
sizes="16 24 32 48 64 128 256 512"

if [ "$mode" = uninstall ]; then
    rm -f "$bin" "$apps" "$prefix/share/metainfo/io.github.rustermx.RustermX.metainfo.xml"
    for s in $sizes; do rm -f "$icons/${s}x${s}/apps/rustermx.png"; done
    rm -rf "$prefix/share/doc/rustermx"
    echo "RustermX removed from $prefix"
    exit 0
fi

install -Dm755 "$here/rustermx" "$bin"
install -Dm644 "$here/share/applications/rustermx.desktop" "$apps"
install -Dm644 "$here/share/metainfo/io.github.rustermx.RustermX.metainfo.xml" \
    "$prefix/share/metainfo/io.github.rustermx.RustermX.metainfo.xml"
install -Dm644 "$here/share/doc/rustermx/THIRD-PARTY-LICENSES.txt" \
    "$prefix/share/doc/rustermx/THIRD-PARTY-LICENSES.txt"
for s in $sizes; do
    install -Dm644 "$here/share/icons/hicolor/${s}x${s}/apps/rustermx.png" "$icons/${s}x${s}/apps/rustermx.png"
done
for f in README.md USER_GUIDE.md CHANGELOG.md LICENSE-MIT LICENSE-APACHE Inter-OFL.txt JetBrainsMono-OFL.txt; do
    install -Dm644 "$here/$f" "$prefix/share/doc/rustermx/$f"
done
if [ -d "$here/font-licenses" ]; then
    install -d "$prefix/share/doc/rustermx/font-licenses"
    install -m644 "$here"/font-licenses/* "$prefix/share/doc/rustermx/font-licenses/"
fi
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$prefix/share/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$icons" || true
echo "RustermX installed in $prefix"
case ":$PATH:" in *":$prefix/bin:"*) ;; *) echo "note: $prefix/bin is not in your PATH; start RustermX from the application menu." ;; esac
