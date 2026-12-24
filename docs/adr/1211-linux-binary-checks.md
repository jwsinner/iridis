# 1211 — The Linux binary is checked from its own bytes: glibc ≤ 2.35, an allowed list of libraries tied to `install.sh`, no debug info, no trace of the build machine

**Status:** accepted. Amended 2026-12-24 by the lead (fef9328): `demo windows` now passes the same `--remap-path-prefix` pairs (and `/clang:-ffile-prefix-map` for clang-cl), and its build from 9894c4f has no trace of the home folder or user name; the scan stays a warning there. `demo macos` passes the same pairs too (`-ffile-prefix-map` for clang), not yet verified on a Mac.
**Date:** 2026-12-24 · **Decided by:** implementing agent for ticket LX-01, under spec §13.0 · **Tickets:** LX-01 · **Related:** ADRs 0280 (`demo check` for the Windows exe), 1210, 1212

## Context
A Linux binary that runs on the build machine can still fail on a tester's: a newer glibc
symbol, a library their distribution doesn't install, or a dependency that started
linking OpenSSL. These failures appear only on someone else's machine, after the package
has been sent. A release binary also records source paths (panic locations, C
`__FILE__`), and with them the build machine's home folder and user name.

## Research
- **Symbol versions.** `.gnu.version_r` lists, per library, the versions the binary
  needs (`libc.so.6`: `GLIBC_2.2.5` … `GLIBC_2.35`). The highest `GLIBC_x.y` is the oldest
  glibc it starts on. A host (Ubuntu 24.04) build asks for `GLIBC_2.39`; the 22.04 image's
  build asks for 2.35 at most.
- **`NEEDED`** of the 22.04 build: `libxcb.so.1`, `libxkbcommon.so.0`,
  `libxkbcommon-x11.so.0`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`,
  `ld-linux-x86-64.so.2`. `libvulkan.so.1` and `libwayland-client.so.0` are named in the
  binary's strings and loaded with `dlopen` (`ash`, `wayland-backend`'s `dlopen`
  feature). OpenSSL and zstd are not linked (rustls; no zstd user), so nothing needs to
  be made static.
- **Paths.** The first 22.04 build, with `--remap-path-prefix` for Rust only, still held
  the home folder 13 times: tree-sitter's C sources, through `assert`'s `__FILE__`. GCC
  and clang take `-ffile-prefix-map=old=new`, and the `cc` crate passes `CFLAGS` through.
  With both, the scan finds nothing. `std` paths are already `/rustc/<hash>/`.
- **Size.** Release with `line-tables-only` debug info stripped (`strip = "debuginfo"`):
  117 MB. Stripping symbols too would make it 87 MB, but backtraces would lose function
  names. The `.tar.gz` is 37 MB.
- **Tools.** `objdump` and `readelf` are not on every builder (`demo linux` only needs
  Docker and rustup). The three ELF tables needed take about 200 lines of Rust and can be
  tested on bytes the test builds.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Parse the ELF in the xtask; fail on glibc > 2.35, a library outside the allowed list or outside `install.sh`'s table, a linked Vulkan or Wayland, RPATH, `.debug_*`, the home folder or the user name as a word** | Milliseconds | Fails at build time, naming the fix; unit tests on constructed ELF bytes | — | The list needs an edit (and an ADR) when a dependency adds a library |
| B. Shell out to `objdump -T`/`-p` | Same | binutils on every builder | — | Parsing text output |
| C. Check nothing; rely on the smoke test | — | Smoke catches only what its distributions lack | — | A library the four images happen to have slips through |

## Decision
Option A, in `xtask/src/demo/elf.rs` and `linux.rs` (`check_elf`, `private_traces`),
run by `demo linux` on every build and by `demo linux-check <binary>` on any binary.
- **glibc:** the highest `GLIBC_x.y` must be ≤ 2.35; `GLIBC_PRIVATE` fails.
- **Interpreter** `/lib64/ld-linux-x86-64.so.2`; no `RPATH`/`RUNPATH`.
- **Libraries:** glibc's own and `libgcc_s.so.1` pass. Any other `NEEDED` must match the
  allowed list (`libxkbcommon.so.0`, `libxkbcommon-x11.so.0`, `libxcb*`, `libX11*`,
  `libwayland-*`, `libfontconfig.so.1`, `libfreetype.so.6`) **and** be a row of
  `install.sh`'s `LIBS` table, so the script checks every library the binary links.
  `libssl`/`libcrypto`/`libzstd` are not on the list: they are not linked, and adding
  them needs an ADR.
- **`dlopen`:** `libvulkan.so.1` and `libwayland-client.so.0` must not be in `NEEDED`,
  and must be in the table.
- **Debug info:** no `.debug_*` section. The build sets
  `CARGO_PROFILE_RELEASE_DEBUG=false` and `CARGO_PROFILE_RELEASE_STRIP=debuginfo`.
- **Privacy:** `--remap-path-prefix` and `-ffile-prefix-map` map, in this order, the home
  folder → `/home/builder`, `CARGO_HOME` → `/cargo`, `RUSTUP_HOME` → `/rustup`, the
  repository → `/iridis`, and the target dir → `/target`. The last match wins, so the
  specific pairs override the home folder's. The scan then fails the build if the
  binary's bytes hold the home folder, or the user name as a whole word. Names under 4
  letters and common account names (`root`, `user`, `ubuntu`, …) are not searched as
  words.
- **Windows and macOS:** `demo windows`/`demo check` and `demo macos` run the same scan,
  as a warning only. Their builds don't remap paths yet, and turning the warning into a
  failure needs a remapped build verified on each platform (not done here).

## Reasoning
1. **Performance.** No change to the app. The checks take milliseconds.
2. **Developer experience.** A portability problem fails the lead's build with the fix in
   the message, instead of a tester's launch. Tying the allowed libraries to the install
   script's table keeps the two from drifting apart.
3. **UI polish.** None.

## Tests
`elf::tests` (needed, interpreter, runpath, versions and section names from constructed
ELF bytes; numeric version order; rejects non-ELF64; reads `/bin/sh`), `linux::tests`
(`elf_checks_pass_a_good_binary`, `elf_checks_catch_new_glibc_unknown_libraries_and_linked_vulkan`,
`private_traces_find_the_home_folder_and_the_user_name_as_a_word`,
`install_table_is_well_formed_and_covers_the_dlopened_libraries`). On a real binary:
`demo linux-check` on a host-built debug `iridis` fails with "needs glibc 2.39" and
"still has .debug_* sections"; the 22.04 package build passes.
