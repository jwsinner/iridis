# Valgrind for instruction-count benchmarks on hosts without it (perf/README.md).
# Built and used by `cargo xtask bench instr` as `iridis-bench:valgrind`.
# Only Valgrind runs inside the container; cargo and gungraun-runner stay on the host,
# and the workspace is mounted at the same path, so the base image must match the
# host's glibc (Ubuntu 24.04 here and on GitHub's ubuntu-24.04 runners).
FROM ubuntu:24.04
RUN apt-get update \
 && apt-get install -y --no-install-recommends valgrind libc6-dbg \
 && rm -rf /var/lib/apt/lists/*
