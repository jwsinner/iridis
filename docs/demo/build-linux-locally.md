# Build the Linux package locally

The Linux package is one `.tar.gz` with an install script
([ADR 1210](../adr/1210-linux-package-tarball-built-on-ubuntu-22-04.md)). A tester runs

```sh
tar xzf Iridis-demo-linux-x86_64.tar.gz && ./Iridis-demo-linux-x86_64/install.sh
```

and Iridis is in their app menu and on their `PATH`. The tester's side is
[README-linux.md](README-linux.md), which ships in the package.

## Build it

You need Linux x86-64 with Docker, rustup (the repository pins the toolchain), and about
6 GB free for the build folder. Nothing else: the C toolchain and the `-dev` libraries are
in the build image.

```sh
cargo xtask demo linux --smoke
# → target/demo/Iridis-demo-linux-x86_64.tar.gz
#   target/demo/Iridis-demo-linux-x86_64/          the same files, unpacked
#   target/demo/Iridis-demo-linux-x86_64.build.txt commit, checks, hashes, smoke results
```

The first run builds the image `iridis-linux-package:<hash>` from
`xtask/docker/linux-package.Dockerfile` (it pulls `ubuntu:22.04`). Its tag is a hash of the
Dockerfile, so an edited Dockerfile is rebuilt on the next run. A clean release build takes
about 9 minutes on a busy 16-core host, and later builds are incremental.

| Option | Effect |
|---|---|
| `--smoke` | After packaging, the install tests below |
| `--target-dir <dir>` | Cargo target dir for the container build (default `target/linux-package`). Never share one with another worktree |
| `--image <name>` | Use this build image instead of the Dockerfile's |
| `--out <dir>` | Where the package goes (default `target/demo`) |
| `--allow-dirty` | Package uncommitted changes (the version then ends in `-dirty`) |

`cargo xtask demo linux-smoke [<tar.gz>] [--distros a,b] [--screenshots <dir>]` reruns the
install tests on a package built earlier. `cargo xtask demo linux-check <binary>` runs the
binary checks below on any Linux binary.

### What it does and checks

1. **Refuses a dirty tree**, like `demo windows` and `demo macos`.
2. **Builds** `cargo build --release --locked -p ide-ui` in the Ubuntu 22.04 image, as your
   user, with `~/.cargo`, `~/.rustup`, the repository and the target dir mounted at their
   own paths. Debug info is stripped (symbols stay, so backtraces name functions).
   `--remap-path-prefix` (Rust) and `-ffile-prefix-map` (C) map the home folder, the cargo
   and rustup folders, the repository and the target dir to `/home/builder`, `/cargo`,
   `/rustup`, `/iridis` and `/target`.
3. **Checks the binary** ([ADR 1211](../adr/1211-linux-binary-checks.md)) and fails on any
   of these:
   - the interpreter is not `/lib64/ld-linux-x86-64.so.2`;
   - a `GLIBC_x.y` symbol version newer than 2.35;
   - a linked library outside glibc and the allowed list, or one that `install.sh`'s
     `LIBS` table does not check;
   - `libvulkan.so.1` or `libwayland-client.so.0` linked rather than loaded with
     `dlopen`;
   - an `RPATH`/`RUNPATH`, or `.debug_*` sections;
   - the build machine's home folder, or its user name as a word, anywhere in the bytes.
4. **Packages** `iridis`, `install.sh`, `uninstall.sh`, `README.md`,
   `THIRD-PARTY-NOTICES.txt`, `LICENSE`, `NOTICE`, `VERSION` (`0.0.1-<commit>`), the launcher entry template
   and `sample_project/` into a reproducible `.tar.gz` (owner 0, the commit's time), reads
   it back, and runs `shellcheck` on the scripts if it is installed.
5. **With `--smoke`** ([ADR 1213](../adr/1213-linux-install-tests-in-fresh-containers.md)),
   in fresh `ubuntu:22.04`, `ubuntu:24.04`, `debian:12` and `fedora:latest` containers
   (`--distros arch` adds `archlinux:latest`), as a normal user (on Debian 12 with a space
   in the home folder's name):
   - `install.sh` without the libraries: it must print the right `sudo apt …` or
     `sudo dnf …` command, exit non-zero and write nothing;
   - root installs exactly those packages, then `install.sh` must succeed; the layout, the
     launcher entry (`desktop-file-validate` on 22.04), the `PATH` note and the Vulkan
     warning (shown exactly when no driver is installed) are checked;
   - the same package again, then a newer version, then back;
   - Xvfb, Mesa's software Vulkan (lavapipe) and a font are installed, and `iridis` from
     `~/.local/bin` must open `sample_project` and show `lib/sample_bank.ex`
     (`IRIDIS_TRACE_EXIT_AFTER=editor.file_visible`);
   - the window's X11 class must be `dev.iridis.Iridis`, and a screenshot is saved as
     `lx-<distro>.png`. It must not be black on Ubuntu 24.04, Fedora and Arch. On Ubuntu
     22.04 and Debian 12 it is black (their Mesa's software Vulkan under Xvfb; ADR 1213),
     which is reported, not failed;
   - `uninstall.sh`: nothing of Iridis may be left in the home folder except
     `~/.local/state/iridis` (kept on purpose) and caches.

   The containers (`lx-smoke-*`) are removed afterwards, also on failure. The tests
   download distribution packages from the distributions' mirrors.

## Troubleshooting

| Message | Fix |
|---|---|
| `could not run docker` | Install Docker and add yourself to the `docker` group (log out and in) |
| `the working tree has uncommitted changes` | Commit, or pass `--allow-dirty` |
| `needs glibc 2.xx, newer than 2.35` | The binary was built outside the 22.04 image (`--image` pointing elsewhere?) |
| `links libfoo.so.N, which is not in the allowed list` | A new dependency links a system library. Prefer `dlopen` or a static build; otherwise record why in an ADR and add it to `ALLOWED_LIBS` and to `install.sh`'s `LIBS` table with each distribution's package |
| `links libfoo.so.N, which install.sh's LIBS table does not check` | Add a row: soname, then the apt, dnf, pacman and zypper package |
| `holds the build machine's home folder or user name` | A path the remaps miss. The message shows the text around it. Add a remap pair in `xtask/src/demo/linux.rs` (`remaps`) |
| `shellcheck found problems` | Fix them in `xtask/src/demo/linux/*.sh` |
| Smoke: `install.sh named …, expected …` | `/etc/os-release` detection in `install.sh` (`distro_family`) |
| Smoke: `iridis did not start and quit cleanly` | The output ends with the app's last 30 log lines. Rerun one distribution with `cargo xtask demo linux-smoke --distros ubuntu-22.04` |
| Smoke: `left after uninstall.sh` | Something `install.sh` wrote is not in its record (`~/.local/opt/iridis/.install-record`) |

## Not done yet

aarch64 Linux, `.deb` and `.rpm` packages, a signed checksum file, an app icon (there is
none yet in the repository, so the launcher entry has no `Icon=`), and remapping paths in
the Windows and macOS builds (their checks only warn).
