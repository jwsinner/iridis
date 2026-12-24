# Build image for `cargo xtask demo linux` (ADR 1210; docs/demo/build-linux-locally.md).
#
# Ubuntu 22.04 is the glibc baseline (2.35): a binary linked here runs on 22.04 and every
# newer distribution. Only the C toolchain and the -dev packages GPUI's Linux backend links
# against are installed; Rust comes from the host's ~/.cargo and ~/.rustup, mounted at the
# same paths at build time, as for the other images.
#
# `demo linux` tags the image with a hash of this file and builds it when that tag is
# missing, so editing this file rebuilds it on the next run.
FROM ubuntu:22.04
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    build-essential clang pkg-config cmake git ca-certificates \
    libfontconfig-dev libfreetype-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libwayland-dev libx11-xcb-dev libxcb1-dev libvulkan-dev \
    && rm -rf /var/lib/apt/lists/*
