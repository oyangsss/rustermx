#!/usr/bin/env bash
# Builds the Linux release packages of RustermX into dist/:
#   rustermx-<version>-linux-x86_64.tar.gz   (binary, icons, .desktop, install.sh)
#   rustermx_<version>_amd64.deb             (needs dpkg-deb; dpkg-shlibdeps if present)
#   RustermX-<version>-x86_64.AppImage       (needs appimagetool, see APPIMAGETOOL)
#   SHA256SUMS-linux.txt
#
# Build on the OLDEST Ubuntu you support (22.04): the binary then runs on
# 22.04, 24.04 and 26.04, because glibc is backwards compatible only.
#
# Options (environment):
#   SKIP_BUILD=1        use an existing $CARGO_TARGET_DIR/release/rustermx
#   CARGO_TARGET_DIR    cargo target directory (default: target)
#   APPIMAGETOOL        path to appimagetool; AppImage is skipped if unset and
#                       not in PATH
#   FORMATS             space-separated subset of "tar deb appimage"
#   DEB_MAINTAINER      "Name <email>" for the .deb Maintainer field
set -Eeuo pipefail
# Never stop without saying where.
trap 'echo "package.sh: failed at line $LINENO: $BASH_COMMAND" >&2' ERR

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
version=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -n1)
target_dir=${CARGO_TARGET_DIR:-target}
formats=${FORMATS:-"tar deb appimage"}
echo "RustermX $version"

if [ "${SKIP_BUILD:-0}" != 1 ]; then
    cargo build --release --locked --bin rustermx
fi
bin="$target_dir/release/rustermx"
[ -x "$bin" ] || { echo "not found: $bin" >&2; exit 1; }

dist="$root/dist"
work="$dist/linux-work"
rm -rf "$work"
mkdir -p "$work" "$dist"
sizes="16 24 32 48 64 128 256 512"
artifacts=()

# Installs the shared files under $1 as a /usr-style prefix.
stage_prefix() {
    local p=$1
    install -Dm755 "$bin" "$p/bin/rustermx"
    install -Dm644 packaging/linux/rustermx.desktop "$p/share/applications/rustermx.desktop"
    install -Dm644 packaging/linux/io.github.rustermx.RustermX.metainfo.xml \
        "$p/share/metainfo/io.github.rustermx.RustermX.metainfo.xml"
    install -Dm644 THIRD-PARTY-LICENSES.txt "$p/share/doc/rustermx/THIRD-PARTY-LICENSES.txt"
    for s in $sizes; do
        install -Dm644 "assets/icons/rustermx-$s.png" "$p/share/icons/hicolor/${s}x${s}/apps/rustermx.png"
    done
}

# ---------------------------------------------------------------- tarball
if [[ " $formats " == *" tar "* ]]; then
    name="rustermx-$version-linux-x86_64"
    t="$work/$name"
    mkdir -p "$t"
    stage_prefix "$work/tar-prefix"
    cp "$work/tar-prefix/bin/rustermx" "$t/"
    cp -r "$work/tar-prefix/share" "$t/"
    cp packaging/linux/install.sh README.md CHANGELOG.md docs/USER_GUIDE.md LICENSE-MIT LICENSE-APACHE \
        assets/fonts/Inter-OFL.txt assets/fonts/JetBrainsMono-OFL.txt "$t/"
    mkdir -p "$t/font-licenses"
    cp assets/fonts/terminal/*.txt assets/fonts/terminal/*.md "$t/font-licenses/"
    tar -C "$work" --owner=0 --group=0 -czf "$dist/$name.tar.gz" "$name"
    artifacts+=("$dist/$name.tar.gz")
    echo "tarball: $dist/$name.tar.gz"
fi

# ---------------------------------------------------------------- .deb
if [[ " $formats " == *" deb "* ]]; then
    d="$work/deb"
    stage_prefix "$d/usr"
    doc="$d/usr/share/doc/rustermx"
    install -Dm644 README.md "$doc/README.md"
    install -Dm644 docs/USER_GUIDE.md "$doc/USER_GUIDE.md"
    install -Dm644 assets/fonts/Inter-OFL.txt "$doc/Inter-OFL.txt"
    install -Dm644 assets/fonts/JetBrainsMono-OFL.txt "$doc/JetBrainsMono-OFL.txt"
    install -d "$doc/font-licenses"
    install -m644 assets/fonts/terminal/*.txt assets/fonts/terminal/*.md "$doc/font-licenses/"
    gzip -9n -c CHANGELOG.md > "$doc/changelog.gz"
    chmod 644 "$doc/changelog.gz"
    {
        echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
        echo "Upstream-Name: RustermX"
        echo
        echo "Files: *"
        echo "Copyright: 2026 The RustermX developers"
        echo "License: MIT or Apache-2.0"
        echo " On Debian systems the Apache License 2.0 is in"
        echo " /usr/share/common-licenses/Apache-2.0. The MIT license follows."
        echo " ."
        sed -e 's/^$/./' -e 's/^/ /' LICENSE-MIT
        echo
        echo "Files: assets/fonts/*"
        echo "Copyright: The Inter Project Authors; The JetBrains Mono Project Authors"
        echo "License: OFL-1.1"
        echo " Inter and JetBrains Mono NL are embedded in the rustermx binary. The full"
        echo " licence texts are in /usr/share/doc/rustermx/Inter-OFL.txt and"
        echo " /usr/share/doc/rustermx/JetBrainsMono-OFL.txt."
        echo
        echo "Files: assets/fonts/terminal/*"
        echo "Copyright: The authors of each font (see the licence files)"
        echo "License: OFL-1.1 and Ubuntu-Font-Licence-1.0 and MIT and Bitstream-Vera"
        echo " Terminal fonts embedded in the rustermx binary: Fira Code, Cascadia Code,"
        echo " Cascadia Mono, Source Code Pro, IBM Plex Mono, Roboto Mono, Inconsolata,"
        echo " Victor Mono, Geist Mono, Commit Mono and JetBrains Mono Bold (OFL-1.1),"
        echo " Ubuntu Mono (Ubuntu Font Licence 1.0) and Hack (MIT and Bitstream Vera)."
        echo " The licence texts are in /usr/share/doc/rustermx/font-licenses/."
    } > "$doc/copyright"

    # Linked libraries (libc, libgcc) come from dpkg-shlibdeps when it is
    # available. The windowing and GL libraries are loaded at run time
    # (dlopen) by winit/glutin, so dpkg-shlibdeps cannot see them: they are
    # listed explicitly.
    shlibs="libc6 (>= 2.35), libgcc-s1"
    if command -v dpkg-shlibdeps >/dev/null 2>&1; then
        mkdir -p "$work/shlibs/debian"
        printf 'Source: rustermx\n\nPackage: rustermx\nArchitecture: amd64\n' > "$work/shlibs/debian/control"
        # Optional: on failure the fixed list above is used instead.
        if out=$(cd "$work/shlibs" && dpkg-shlibdeps -O "$d/usr/bin/rustermx" 2>"$work/shlibdeps.log"); then
            detected=$(printf '%s\n' "$out" | sed -n 's/^shlibs:Depends=//p')
            if [ -n "$detected" ]; then shlibs=$detected; fi
        else
            echo "warning: dpkg-shlibdeps failed, using \"$shlibs\" (details: $work/shlibdeps.log)" >&2
        fi
    fi
    dlopened="libgl1, libegl1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxrandr2, libxi6, libwayland-client0, libwayland-cursor0, libwayland-egl1"
    size_kb=$(du -sk "$d/usr" | cut -f1)
    mkdir -p "$d/DEBIAN"
    cat > "$d/DEBIAN/control" <<EOF
Package: rustermx
Version: $version
Section: net
Priority: optional
Architecture: amd64
Maintainer: ${DEB_MAINTAINER:-RustermX developers <maintainer@rustermx.invalid>}
Installed-Size: $size_kb
Depends: $shlibs, $dlopened
Conflicts: nexterm
Replaces: nexterm
Recommends: xdg-desktop-portal, xdg-desktop-portal-gtk | xdg-desktop-portal-kde | xdg-desktop-portal-gnome, gnome-keyring | kwalletmanager
Description: lightweight SSH, SFTP and FTP client
 RustermX is a native desktop SSH terminal and SFTP / FTP / FTPS file
 manager. It organises sessions in groups, verifies SSH host keys,
 supports keys, agents, jump hosts and proxies, transfers files in a
 dual-pane view, and can save passwords in the desktop keyring
 (Secret Service).
EOF
    # Refresh the menu and icon caches like other desktop packages do.
    cat > "$d/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t /usr/share/icons/hicolor || true
fi
exit 0
EOF
    cp "$d/DEBIAN/postinst" "$d/DEBIAN/postrm"
    sed -i 's/= configure/= remove/' "$d/DEBIAN/postrm"
    chmod 755 "$d/DEBIAN/postinst" "$d/DEBIAN/postrm"
    deb="$dist/rustermx_${version}_amd64.deb"
    dpkg-deb --root-owner-group -Zxz --build "$d" "$deb"
    artifacts+=("$deb")
    echo "deb: $deb"
fi

# ---------------------------------------------------------------- AppImage
if [[ " $formats " == *" appimage "* ]]; then
    tool=${APPIMAGETOOL:-$(command -v appimagetool || true)}
    if [ -z "$tool" ]; then
        echo "warning: appimagetool not found: AppImage skipped" >&2
    else
        a="$work/RustermX.AppDir"
        stage_prefix "$a/usr"
        cp packaging/linux/rustermx.desktop "$a/rustermx.desktop"
        cp assets/icons/rustermx-256.png "$a/rustermx.png"
        ln -s rustermx.png "$a/.DirIcon"
        cat > "$a/AppRun" <<'EOF'
#!/bin/sh
# Only the RustermX binary is bundled: it links libc and libgcc, and loads the
# system's GL, X11 and Wayland libraries at run time.
here=$(dirname "$(readlink -f "$0")")
exec "$here/usr/bin/rustermx" "$@"
EOF
        chmod 755 "$a/AppRun"
        img="$dist/RustermX-$version-x86_64.AppImage"
        # APPIMAGE_EXTRACT_AND_RUN lets appimagetool (itself an AppImage) run
        # without FUSE, e.g. in containers and CI.
        ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "$a" "$img"
        artifacts+=("$img")
        echo "appimage: $img"
    fi
fi

(cd "$dist" && for f in "${artifacts[@]}"; do sha256sum "$(basename "$f")"; done) > "$dist/SHA256SUMS-linux.txt"
cat "$dist/SHA256SUMS-linux.txt"
