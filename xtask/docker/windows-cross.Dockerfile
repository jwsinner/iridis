# Build image for `cargo xtask demo windows` on Linux (ADRs 0280 and 1233;
# docs/demo/build-windows-locally.md, "Cross-build on Linux").
#
# cargo-xwin cross-builds the MSVC target with clang-cl, lld-link and llvm-lib, linking
# against the MSVC CRT and Windows SDK libraries it downloads into ~/.cache/cargo-xwin (under
# Microsoft's licence) on first use. Rust comes from the host's ~/.cargo and ~/.rustup,
# mounted at the same paths at build time; cargo-xwin itself is in this image, so the host
# needs none. This is the recipe of the `iridis-xwin:spike` image the demo was first built in.
#
# `demo windows` tags the image with a hash of this file and builds it when that tag is
# missing, so editing this file rebuilds it on the next run.
FROM ubuntu:24.04
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    clang-18 lld-18 llvm-18 ca-certificates build-essential cmake pkg-config vkd3d-compiler curl \
    && rm -rf /var/lib/apt/lists/* \
    && for t in clang clang++ clang-cl lld lld-link ld.lld; do ln -sf /usr/bin/$t-18 /usr/local/bin/$t 2>/dev/null || true; done \
    && ln -sf /usr/lib/llvm-18/bin/clang /usr/local/bin/clang-cl \
    && ln -sf /usr/lib/llvm-18/bin/lld /usr/local/bin/lld-link \
    && for t in llvm-lib llvm-rc llvm-ar llvm-dlltool llvm-ranlib; do ln -sf /usr/lib/llvm-18/bin/$t /usr/local/bin/$t; done
# cargo-xwin 0.25.0 (MIT), the release binary, checked against its published SHA-256.
RUN curl -fsSL --proto '=https' -o /tmp/cargo-xwin.tar.gz \
      https://github.com/rust-cross/cargo-xwin/releases/download/v0.25.0/cargo-xwin-v0.25.0.x86_64-unknown-linux-musl.tar.gz \
    && echo "0f09f9df77889309550cf868f38172b3adc103f6509078c1130c145fc3016a85  /tmp/cargo-xwin.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/cargo-xwin.tar.gz -C /usr/local/bin cargo-xwin \
    && rm /tmp/cargo-xwin.tar.gz \
    && cargo-xwin --version
