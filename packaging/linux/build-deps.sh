#!/bin/sh
# Installs what building RustermX needs on Ubuntu 22.04 / 24.04 / 26.04
# (run with sudo). The packaging tools (dpkg-dev, file) are included.
set -eu
apt-get update
DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    build-essential pkg-config dpkg-dev file curl ca-certificates \
    libxkbcommon-dev libgl1-mesa-dev libegl1-mesa-dev libwayland-dev \
    libx11-dev libxcursor-dev libxrandr-dev libxi-dev
