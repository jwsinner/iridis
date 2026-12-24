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
#
# Pinned (ADR 1237), so a fresh machine compiles the exe's C code with the same clang as
# the published zip: the base by its index digest (the 24.04 image of 2026-09-18), and
# LLVM 18 by version. If the archive ever drops that version, apt stops with "Version ...
# was not found": update the pin and the ADR. The other packages serve build scripts that
# run on Linux and put nothing of their own into the exe; they take the archive's current
# versions. cargo-xwin is x86_64 only here (`demo windows` refuses other hosts first).
FROM ubuntu:24.04@sha256:534baea6a22c03a63003dbc8dbe78fe34bc0d7e595d9a9dc9834884ff530eb55
ARG LLVM=1:18.1.3-1ubuntu1
RUN [ "$(uname -m)" = x86_64 ] || { echo "this image needs an x86_64 machine (cargo-xwin's release binary is x86_64), not $(uname -m)" >&2; exit 1; } \
    && apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    clang-18=$LLVM lld-18=$LLVM llvm-18=$LLVM libllvm18=$LLVM libclang-cpp18=$LLVM libclang1-18=$LLVM \
    libclang-common-18-dev=$LLVM llvm-18-linker-tools=$LLVM llvm-18-runtime=$LLVM \
    ca-certificates build-essential cmake pkg-config vkd3d-compiler curl \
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
