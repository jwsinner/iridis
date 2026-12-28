//! `cargo xtask demo linux`: the Linux package, a `.tar.gz` with an install script (ADRs
//! 1210–1213, docs/demo/build-linux-locally.md).
//!
//! The release binary is built in an Ubuntu 22.04 container (glibc 2.35, the oldest system
//! it runs on), with the host's `~/.cargo` and `~/.rustup` mounted at the same paths and
//! every build-machine path remapped. The checks then read the binary itself: its glibc
//! symbol versions, the libraries it links (each one must be in `install.sh`'s table, so
//! the script checks for it), no debug information, and no trace of the build machine's
//! home folder or user name.
//!
//! Output (`target/demo/` by default):
//! ```text
//! Iridis-demo-linux-x86_64/
//!   iridis                    the app (opens sample_project/ when started from here)
//!   install.sh, uninstall.sh  per-user install under ~/.local, no sudo
//!   README.md                 docs/demo/README-linux.md
//!   THIRD-PARTY-NOTICES.txt   cargo xtask notices for x86_64-unknown-linux-gnu
//!   VERSION                   <workspace version>-<commit>
//!   share/dev.iridis.Iridis.desktop   the launcher entry, filled in by install.sh
//!   sample_project/           the tracked files of fixtures/library
//! Iridis-demo-linux-x86_64.tar.gz
//! Iridis-demo-linux-x86_64.build.txt  commit, checks, hashes
//! ```
//!
//! `--smoke` (or `demo linux-smoke [<tar.gz>]`) then installs the package in fresh
//! containers of several distributions as a normal user and starts it (see [`smoke`]).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::elf;
use super::macos::{BUNDLE_ID, Entry};
use super::tar;
use crate::util::{self, Res};

/// The package's folder and archive name.
pub const PACKAGE: &str = "Iridis-demo-linux-x86_64";
/// The Rust target.
pub const TRIPLE: &str = "x86_64-unknown-linux-gnu";
/// The newest glibc symbol version the binary may ask for: Ubuntu 22.04's.
pub const GLIBC_MAX: (u32, u32) = (2, 35);
/// The ELF interpreter every glibc x86-64 distribution has.
pub const INTERP: &str = "/lib64/ld-linux-x86-64.so.2";
/// The build image's Dockerfile, relative to the repository root.
pub const DOCKERFILE: &str = "xtask/docker/linux-package.Dockerfile";
/// The build image's name; the tag is a hash of the Dockerfile.
pub const IMAGE_NAME: &str = "iridis-linux-package";

/// The per-user install script shipped in the package.
pub const INSTALL_SH: &str = include_str!("linux/install.sh");
/// Its undo.
pub const UNINSTALL_SH: &str = include_str!("linux/uninstall.sh");

/// Libraries every glibc system has (glibc itself and GCC's runtime): never checked by
/// `install.sh`.
pub const BASE_LIBS: [&str; 9] = [
    "libc.so.6",
    "libm.so.6",
    "libpthread.so.0",
    "libdl.so.2",
    "librt.so.1",
    "libutil.so.1",
    "libresolv.so.2",
    "libgcc_s.so.1",
    "ld-linux-x86-64.so.2",
];

/// Libraries the binary may link besides [`BASE_LIBS`] (`*` ends a prefix). Each one it
/// does link must also be in `install.sh`'s table.
pub const ALLOWED_LIBS: [&str; 7] = [
    "libxkbcommon.so.0",
    "libxkbcommon-x11.so.0",
    "libxcb*",
    "libX11*",
    "libwayland-*",
    "libfontconfig.so.1",
    "libfreetype.so.6",
];

/// Loaded at run time with `dlopen`, so never in `NEEDED`, but `install.sh` checks them.
pub const DLOPENED: [&str; 2] = ["libvulkan.so.1", "libwayland-client.so.0"];

/// One row of `install.sh`'s library table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibRow {
    /// `libxcb.so.1`.
    pub soname: String,
    /// The package on apt, dnf, pacman and zypper systems.
    pub packages: [String; 4],
}

/// The `LIBS='…'` table of an install script.
pub fn lib_table(script: &str) -> Res<Vec<LibRow>> {
    let start = script
        .find("\nLIBS='\n")
        .ok_or("install.sh has no LIBS table")?
        + "\nLIBS='\n".len();
    let len = script[start..]
        .find("\n'\n")
        .ok_or("install.sh's LIBS table is not closed")?;
    let mut rows = Vec::new();
    for line in script[start..start + len].lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let [soname, a, d, p, z] = cols.as_slice() else {
            return Err(format!("install.sh LIBS row {line:?}: expected 5 columns"));
        };
        rows.push(LibRow {
            soname: (*soname).to_owned(),
            packages: [*a, *d, *p, *z].map(str::to_owned),
        });
    }
    Ok(rows)
}

fn allowed(lib: &str) -> bool {
    ALLOWED_LIBS.iter().any(|a| match a.strip_suffix('*') {
        Some(prefix) => lib.starts_with(prefix),
        None => lib == *a,
    })
}

/// Checks a parsed binary against the package's rules. `Ok(report)` or `Err(errors)`.
pub fn check_elf(
    info: &elf::Info,
    bytes: &[u8],
    table: &[LibRow],
) -> Result<Vec<String>, Vec<String>> {
    let mut report = Vec::new();
    let mut errors = Vec::new();
    if info.machine != elf::EM_X86_64 {
        errors.push(format!("machine {} is not x86-64", info.machine));
    }
    match info.interp.as_deref() {
        Some(INTERP) => report.push(format!("interpreter: {INTERP}")),
        other => errors.push(format!("interpreter {other:?}, expected {INTERP}")),
    }
    match elf::max_glibc(info) {
        Some(v) if v <= GLIBC_MAX => report.push(format!(
            "glibc: needs {}.{} at most (limit {}.{}: Ubuntu 22.04)",
            v.0, v.1, GLIBC_MAX.0, GLIBC_MAX.1
        )),
        Some(v) => errors.push(format!(
            "needs glibc {}.{}, newer than {}.{} (Ubuntu 22.04): build it in the 22.04 image",
            v.0, v.1, GLIBC_MAX.0, GLIBC_MAX.1
        )),
        None => errors.push("no GLIBC_ symbol versions: not a glibc binary?".into()),
    }
    let other: Vec<String> = info
        .versions
        .values()
        .flatten()
        .filter(|n| n.starts_with("GLIBC_") && elf::glibc_version(n).is_none())
        .cloned()
        .collect();
    if !other.is_empty() {
        errors.push(format!("asks for private glibc symbols: {other:?}"));
    }
    if !info.rpaths.is_empty() {
        errors.push(format!("has RPATH/RUNPATH {:?}", info.rpaths));
    }
    let in_table: BTreeSet<&str> = table.iter().map(|r| r.soname.as_str()).collect();
    for lib in &info.needed {
        if BASE_LIBS.contains(&lib.as_str()) {
            continue;
        }
        if !allowed(lib) {
            errors.push(format!(
                "links {lib}, which is not in the allowed list (ADR 1211): load it with \
                 dlopen, link it statically, or record why in an ADR and add it"
            ));
        } else if !in_table.contains(lib.as_str()) {
            errors.push(format!(
                "links {lib}, which install.sh's LIBS table does not check: add its packages"
            ));
        }
    }
    report.push(format!("links: {}", info.needed.join(" ")));
    for lib in DLOPENED {
        if info.needed.iter().any(|n| n == lib) {
            errors.push(format!("{lib} is linked; it should be loaded with dlopen"));
        } else if !contains(bytes, lib.as_bytes()) {
            report.push(format!(
                "WARNING {lib} is neither linked nor named in the binary"
            ));
        }
        if !in_table.contains(lib) {
            errors.push(format!("install.sh's LIBS table does not check {lib}"));
        }
    }
    report.push(format!("loads with dlopen: {}", DLOPENED.join(" ")));
    if elf::has_debug_info(info) {
        errors.push("still has .debug_* sections".into());
    } else {
        report.push("debug info: none".into());
    }
    if errors.is_empty() {
        Ok(report)
    } else {
        Err(errors)
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// User names too common to search for as a word (they occur in ordinary strings). Compared
/// without case.
const COMMON_USERS: [&str; 11] = [
    "root",
    "user",
    "admin",
    "build",
    "builder",
    "runner",
    "ubuntu",
    "debian",
    "owner",
    "administrator",
    "guest",
];

/// Whether `p` is a Windows path (`C:\…`, `C:/…` or `\\server\…`): compared without case.
fn is_windows_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
        || p.starts_with("\\\\")
}

/// UTF-16LE bytes of `s`: how Windows code (and MSVC's `assert`) stores wide strings.
fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// `s` with every byte outside `A-Z a-z 0-9 - . _ ~ / :` written as `%XX`: how a path
/// appears in a `file://` URI (`First Last` → `First%20Last`).
fn percent_encoded(s: &str) -> String {
    percent_encoded_keeping(s, b"-._~/:")
}

/// `s` as the `url` crate (and so lsp-types) and Elixir's `URI.encode` write a path: like
/// [`percent_encoded`], but RFC 3986's sub-delimiters and `@` stay as they are
/// (`Ann O'Hara` → `Ann%20O'Hara`, not `Ann%20O%27Hara`).
fn percent_encoded_url(s: &str) -> String {
    percent_encoded_keeping(s, b"-._~/:!$&'()*+,;=@")
}

fn percent_encoded_keeping(s: &str, keep: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || keep.contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Every `(offset, index)` where `needles[index]` occurs in `hay`, ASCII case ignored if
/// `fold`, in offset order. One pass over `hay` for all the needles: a table of their first
/// bytes skips most offsets (the scan reads every tracked file, about 74 MB).
fn find_any(hay: &[u8], needles: &[Vec<u8>], fold: bool) -> Vec<(usize, usize)> {
    let mut first = [false; 256];
    for n in needles.iter().filter(|n| !n.is_empty()) {
        first[usize::from(n[0])] = true;
        if fold {
            first[usize::from(n[0].to_ascii_lowercase())] = true;
            first[usize::from(n[0].to_ascii_uppercase())] = true;
        }
    }
    let mut out = Vec::new();
    for (i, c) in hay.iter().enumerate() {
        if !first[usize::from(*c)] {
            continue;
        }
        for (k, n) in needles.iter().enumerate() {
            let Some(w) = hay.get(i..i + n.len()) else {
                continue;
            };
            let hit = if fold {
                w.eq_ignore_ascii_case(n)
            } else {
                w == n.as_slice()
            };
            if hit && !n.is_empty() {
                out.push((i, k));
            }
        }
    }
    out
}

/// What [`private_traces`] looks for: the build machine's home folder in every form it is
/// written in, and the user name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// The home folder as written: as given; on Windows also with `/`, as in a `file://`
    /// URI (`c%3A/Users/First%20Last`), as Git Bash writes it (`/c/Users/…`), and its 8.3
    /// short name (`C:\Users\FIRSTL~1`) if it has one.
    homes: Vec<String>,
    user: String,
    /// A Windows home: paths and the user name are compared without case, and the user
    /// name only counts next to `\` or before `@` (see [`private_traces`]).
    windows: bool,
}

impl Identity {
    /// The identity of `home` and `user`, with no 8.3 short name.
    #[cfg(test)]
    pub fn new(home: &str, user: &str) -> Self {
        Self::with_short_home(home, user, None)
    }

    /// The identity of `home` and `user`, plus the home folder's 8.3 short name (Windows).
    pub fn with_short_home(home: &str, user: &str, short: Option<&str>) -> Self {
        let windows = is_windows_path(home);
        let mut homes: Vec<String> = Vec::new();
        let mut add = |s: String| {
            let s = s.trim_end_matches(['/', '\\']).to_owned();
            let seen = homes.iter().any(|h| {
                if windows {
                    h.eq_ignore_ascii_case(&s)
                } else {
                    *h == s
                }
            });
            // `C:` or `/c` alone would match everywhere.
            if s.len() > 3 && !seen {
                homes.push(s);
            }
        };
        for h in [Some(home), short].into_iter().flatten() {
            if h.trim_end_matches(['/', '\\']).len() < 4 {
                continue; // a drive or file-system root
            }
            add(h.to_owned());
            if windows {
                // `C:\\Users\\…`, as JSON, an LSP capture or Rust's `{:?}` writes it.
                add(h.replace('\\', "\\\\"));
                let slash = h.replace('\\', "/");
                add(percent_encoded(&slash));
                add(percent_encoded_url(&slash));
                // `file:///c%3A/Users/…`, as VS Code writes it.
                add(percent_encoded(&slash).replacen(':', "%3A", 1));
                let b = slash.as_bytes();
                if b.len() >= 3 && b[1] == b':' {
                    // Git Bash (MSYS): `/c/Users/…`.
                    add(format!(
                        "/{}{}",
                        (b[0] as char).to_ascii_lowercase(),
                        &slash[2..]
                    ));
                }
                add(slash);
            } else {
                add(percent_encoded(h));
                add(percent_encoded_url(h));
            }
        }
        Identity {
            homes,
            user: user.to_owned(),
            windows,
        }
    }
}

/// Whether a machine name (`DESKTOP-1`, as in `Alice@DESKTOP-1 MINGW64`) starts at `at`
/// rather than an e-mail domain (`alice@example.com`): letters, digits, `-` and `_`, not
/// followed by `.`. `ch` reads the character at a byte offset; `step` is its width.
fn before_a_host<'a>(ch: &impl Fn(usize) -> Option<&'a u8>, at: usize, step: usize) -> bool {
    let mut j = at;
    while ch(j).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_') {
        j += step;
    }
    j > at && ch(j) != Some(&b'.')
}

/// Where `bytes` holds the build machine's home folder or its user name: `(offset, the
/// text around it)`, in offset order. Empty means clean.
///
/// - The home folder, in each of [`Identity`]'s forms, as UTF-8 and as UTF-16LE. A Windows
///   home is compared without case (Windows paths are case-insensitive).
/// - The user name, as UTF-8 and as UTF-16LE, if it has at least 4 letters and is not a
///   common account name. On Unix it is a login (`alice`) and counts as a whole word, with
///   its case. On Windows it is a display name (`Mark`, `First Last`) that is often an
///   ordinary word, so it counts, without case, only where it names the account:
///   after `\` (`DESKTOP-1\alice`, `D:\alice\…`) or before `@` and a machine name (Git
///   Bash's `Alice@DESKTOP-1`, not `alice@example.com`).
pub fn private_traces(bytes: &[u8], id: &Identity) -> Vec<(usize, String)> {
    const MAX: usize = 20;
    let fold = id.windows;
    let context = |i: usize, len: usize| {
        let s = i.saturating_sub(24);
        let e = (i + len + 40).min(bytes.len());
        String::from_utf8_lossy(&bytes[s..e])
            .chars()
            .filter(|c| *c != '\0')
            .map(|c| if c.is_control() { '.' } else { c })
            .collect::<String>()
    };
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut hits = Vec::new();
    let user = id.user.as_str();
    let common = COMMON_USERS.iter().any(|c| c.eq_ignore_ascii_case(user));
    // The home forms, then the user name: [UTF-8, UTF-16LE] each.
    let mut needles: Vec<Vec<u8>> = id
        .homes
        .iter()
        .flat_map(|h| [h.as_bytes().to_vec(), utf16le(h)])
        .collect();
    let homes = needles.len();
    if user.len() >= 4 && !common {
        needles.extend([user.as_bytes().to_vec(), utf16le(user)]);
    }
    let found = find_any(bytes, &needles, fold);
    // Home folders first, so a user name inside one is not counted again.
    for &(at, k) in found.iter().filter(|f| f.1 < homes) {
        if hits.len() >= MAX {
            break;
        }
        if !spans.iter().any(|&(s, l)| s <= at && at < s + l) {
            spans.push((at, needles[k].len()));
            hits.push((at, context(at, needles[k].len())));
        }
    }
    let word = |c: Option<&u8>| c.is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
    for &(at, k) in found.iter().filter(|f| f.1 >= homes) {
        if hits.len() >= MAX {
            break;
        }
        // The UTF-16 needle is the second; a wide character is the low byte then 0.
        let (len, step) = (needles[k].len(), if k > homes { 2 } else { 1 });
        let ch = |j: usize| {
            bytes
                .get(j)
                .filter(|_| step == 1 || bytes.get(j + 1) == Some(&0))
        };
        let end = at + len;
        let before = at.checked_sub(step).and_then(ch);
        let after = ch(end);
        let names_account = !id.windows
            || before == Some(&b'\\')
            || (after == Some(&b'@') && before_a_host(&ch, end + step, step));
        if names_account
            && !word(before)
            && !word(after)
            && !spans.iter().any(|&(s, l)| s <= at && at < s + l)
        {
            spans.push((at, len));
            hits.push((at, context(at, len)));
        }
    }
    hits.sort_by_key(|h| h.0);
    hits
}

/// The build machine's identity, for [`private_traces`]: `HOME` and `USER` on Unix;
/// `USERPROFILE`, `USERNAME` and the profile's 8.3 short name on Windows.
pub fn build_identity() -> Identity {
    let (home, user) = identity_from(|k| std::env::var(k).ok(), cfg!(windows));
    let short = short_path(&home);
    Identity::with_short_home(&home, &user, short.as_deref())
}

/// The 8.3 short form of `path` (`C:\Users\FIRSTL~1`), if Windows has one and it differs.
#[cfg(windows)]
fn short_path(path: &str) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetShortPathNameW(long: *const u16, short: *mut u16, len: u32) -> u32;
    }
    if path.is_empty() {
        return None;
    }
    let wide: Vec<u16> = std::ffi::OsStr::new(path)
        .encode_wide()
        .chain([0])
        .collect();
    let mut buf = vec![0u16; 32_768];
    // SAFETY: `wide` is NUL-terminated, and `buf` has room for the `buf.len()` code units
    // the call is told it may write.
    let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    let n = n as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let short = String::from_utf16(&buf[..n]).ok()?;
    (!short.eq_ignore_ascii_case(path)).then_some(short)
}

/// No 8.3 names outside Windows.
#[cfg(not(windows))]
fn short_path(_path: &str) -> Option<String> {
    None
}

/// [`build_identity`] from the environment lookup `get`.
pub(super) fn identity_from(
    get: impl Fn(&str) -> Option<String>,
    windows: bool,
) -> (String, String) {
    let first = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| get(k).filter(|v| !v.trim().is_empty()))
    };
    let home = if windows {
        first(&["USERPROFILE", "HOME"])
    } else {
        first(&["HOME"])
    }
    .unwrap_or_default();
    let user = if windows {
        first(&["USERNAME", "USER"])
    } else {
        first(&["USER", "LOGNAME"])
    }
    .or_else(|| {
        home.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .filter(|n| !n.is_empty() && !n.ends_with(':'))
            .map(str::to_owned)
    })
    .unwrap_or_default();
    (home, user)
}

/// The launcher entry, with `@EXEC@`, `@TRYEXEC@` and `@VERSION@` for `install.sh` to fill
/// in. `StartupWMClass` is the `app_id` the app gives GPUI, which GPUI sets as the X11
/// `WM_CLASS` and the Wayland `app_id`, so the dock groups the window with this entry.
pub fn desktop_template() -> String {
    [
        "[Desktop Entry]",
        "Type=Application",
        "Version=1.4",
        "Name=Iridis",
        "GenericName=Elixir IDE",
        "Comment=Edit, run, test and debug Elixir projects",
        "Exec=@EXEC@ %F",
        "TryExec=@TRYEXEC@",
        "Terminal=false",
        "Categories=Development;IDE;",
        "Keywords=Elixir;Erlang;OTP;Mix;Phoenix;ExUnit;",
        "StartupNotify=true",
        &format!("StartupWMClass={BUNDLE_ID}"),
        "X-Iridis-Version=@VERSION@",
        "X-Iridis-Installed-By=install.sh",
        "",
    ]
    .join("\n")
}

/// The package's files under [`PACKAGE`]`/`, in order.
pub fn layout(
    binary: Vec<u8>,
    version: &str,
    readme: &[u8],
    notices: &str,
    sample: Vec<(String, Vec<u8>)>,
) -> Vec<Entry> {
    let file = |path: &str, data: Vec<u8>, mode: u32| Entry {
        path: path.to_owned(),
        data,
        mode,
    };
    let mut v = vec![
        file("iridis", binary, 0o755),
        file("install.sh", INSTALL_SH.as_bytes().to_vec(), 0o755),
        file("uninstall.sh", UNINSTALL_SH.as_bytes().to_vec(), 0o755),
        file("README.md", readme.to_vec(), 0o644),
        file(
            crate::notices::FILE_NAME,
            notices.as_bytes().to_vec(),
            0o644,
        ),
        file(
            "LICENSE",
            super::LICENCE_FILES[0].1.as_bytes().to_vec(),
            0o644,
        ),
        file(
            "NOTICE",
            super::LICENCE_FILES[1].1.as_bytes().to_vec(),
            0o644,
        ),
        file("VERSION", format!("{version}\n").into_bytes(), 0o644),
        file(
            &format!("share/{BUNDLE_ID}.desktop"),
            desktop_template().into_bytes(),
            0o644,
        ),
    ];
    v.extend(
        sample
            .into_iter()
            .map(|(p, d)| file(&format!("sample_project/{p}"), d, 0o644)),
    );
    v
}

/// The archive items: everything under `PACKAGE/`, with directory entries.
pub fn archive_items(entries: &[Entry]) -> Vec<tar::Item> {
    let files: Vec<tar::Item> = entries
        .iter()
        .map(|e| tar::Item {
            path: format!("{PACKAGE}/{}", e.path),
            data: e.data.clone(),
            mode: e.mode,
        })
        .collect();
    tar::with_dirs(&files)
}

/// The package's version: the workspace version and the commit, `-dirty` for a dirty tree.
pub fn package_version(commit: &str, dirty: bool) -> String {
    format!(
        "{}-{}{}",
        env!("CARGO_PKG_VERSION"),
        &commit[..commit.len().min(12)],
        if dirty { "-dirty" } else { "" }
    )
}

/// Options of `demo linux` and `demo linux-smoke`.
#[derive(Clone, Debug, Default)]
pub struct LinuxOpts {
    /// `--smoke`: after packaging, the container install tests.
    pub smoke: bool,
    /// `--distros a,b`: which containers the smoke test uses.
    pub distros: Option<String>,
    /// `--target-dir`: cargo target dir for the container build.
    pub target_dir: Option<PathBuf>,
    /// `--out`.
    pub out: Option<PathBuf>,
    /// `--image`: build image to use instead of the Dockerfile's.
    pub image: Option<String>,
    /// `--allow-dirty`.
    pub allow_dirty: bool,
    /// `--screenshots <dir>`: where the smoke run's screenshots (`lx-<distro>.png`) go.
    pub screenshot: Option<PathBuf>,
}

/// `<name>:<first 12 hex digits of the Dockerfile's SHA-256>`.
pub(super) fn image_tag(name: &str, dockerfile: &[u8]) -> String {
    format!("{name}:{}", &super::sha256_hex(dockerfile)[..12])
}

/// The build image, built from [`DOCKERFILE`] if it is not there yet.
fn ensure_image(o: &LinuxOpts) -> Res<String> {
    ensure_image_from(DOCKERFILE, IMAGE_NAME, o.image.as_deref(), "ubuntu:22.04")
}

/// `image` if given; otherwise `name` tagged with the hash of `dockerfile` (relative to the
/// repository root), built once when that tag is missing. `base` names what the build pulls.
pub(super) fn ensure_image_from(
    dockerfile: &str,
    name: &str,
    image: Option<&str>,
    base: &str,
) -> Res<String> {
    if let Some(i) = image {
        return Ok(i.to_owned());
    }
    let path = util::root().join(dockerfile);
    let text = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let tag = image_tag(name, &text);
    let have = Command::new("docker")
        .args(["image", "inspect", "--format", "{{.Id}}", &tag])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("could not run docker (is Docker installed and running?): {e}"))?;
    if !have.success() {
        println!("building the image {tag} from {dockerfile} (once; pulls {base})");
        let mut cmd = Command::new("docker");
        cmd.args(["build", "-t", &tag, "-"])
            .stdin(fs::File::open(&path).map_err(|e| e.to_string())?);
        util::run(&mut cmd, "docker build")?;
    }
    Ok(tag)
}

/// `--remap-path-prefix` pairs: build-machine paths → neutral ones. The home folder comes
/// first, so the more specific pairs after it win (rustc and GCC use the last match). The
/// Windows cross-build uses them too (`super::cross_build`).
pub(super) fn remaps(
    home: &Path,
    cargo_home: &Path,
    rustup_home: &Path,
    root: &Path,
    target: &Path,
) -> Vec<(PathBuf, &'static str)> {
    vec![
        (home.to_path_buf(), "/home/builder"),
        (cargo_home.to_path_buf(), "/cargo"),
        (rustup_home.to_path_buf(), "/rustup"),
        (root.to_path_buf(), "/iridis"),
        (target.to_path_buf(), "/target"),
    ]
}

fn container_build(image: &str, target_dir: &Path, commit: &str) -> Res<PathBuf> {
    let root = util::root();
    let home = super::home()?;
    let cargo_home = super::env_dir("CARGO_HOME", || Ok(home.join(".cargo")))?;
    let rustup_home = super::env_dir("RUSTUP_HOME", || Ok(home.join(".rustup")))?;
    fs::create_dir_all(target_dir).map_err(|e| format!("{}: {e}", target_dir.display()))?;
    let uid = util::output(Command::new("id").arg("-u"))?;
    let gid = util::output(Command::new("id").arg("-g"))?;
    let mut cmd = Command::new("docker");
    cmd.args(["run", "--rm", "--name"])
        .arg(format!("lx-build-{}", std::process::id()))
        .arg("--user")
        .arg(format!("{}:{}", uid.trim(), gid.trim()));
    let mut mounts = BTreeSet::new();
    for p in [&cargo_home, &rustup_home, &root, &target_dir.to_path_buf()] {
        mounts.insert(p.clone());
    }
    for m in &mounts {
        cmd.arg("-v")
            .arg(format!("{}:{}", m.display(), m.display()));
    }
    cmd.arg("-w").arg(&root);
    let maps = remaps(&home, &cargo_home, &rustup_home, &root, target_dir);
    let rustflags: Vec<String> = maps
        .iter()
        .map(|(from, to)| format!("--remap-path-prefix={}={to}", from.display()))
        .collect();
    let cflags: Vec<String> = maps
        .iter()
        .map(|(from, to)| format!("-ffile-prefix-map={}={to}", from.display()))
        .collect();
    let path = format!(
        "{}:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        cargo_home.join("bin").display()
    );
    let env: Vec<(&str, String)> = vec![
        ("HOME", home.to_string_lossy().into_owned()),
        ("CARGO_HOME", cargo_home.to_string_lossy().into_owned()),
        ("RUSTUP_HOME", rustup_home.to_string_lossy().into_owned()),
        ("PATH", path),
        (
            "CARGO_TARGET_DIR",
            target_dir.to_string_lossy().into_owned(),
        ),
        ("CARGO_INCREMENTAL", "0".into()),
        ("CARGO_TERM_COLOR", "always".into()),
        // Stripped of debug info (symbols stay, so a backtrace names functions).
        ("CARGO_PROFILE_RELEASE_DEBUG", "false".into()),
        ("CARGO_PROFILE_RELEASE_STRIP", "debuginfo".into()),
        ("CARGO_ENCODED_RUSTFLAGS", rustflags.join("\x1f")),
        // C code (tree-sitter, its grammars) records __FILE__ too.
        ("CFLAGS", cflags.join(" ")),
        ("CXXFLAGS", cflags.join(" ")),
        // The worktree's .git may point outside the mounts; ide-ui's build script takes this.
        ("IRIDIS_COMMIT", commit[..commit.len().min(12)].to_owned()),
    ];
    for (k, v) in &env {
        cmd.arg("-e").arg(format!("{k}={v}"));
    }
    cmd.arg(image)
        .args(["cargo", "build", "--release", "--locked", "-p", "ide-ui"]);
    println!("running: {cmd:?}");
    util::run(&mut cmd, "container build")?;
    let exe = target_dir.join("release/iridis");
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(format!(
            "the build finished but {} is missing",
            exe.display()
        ))
    }
}

/// `demo linux`.
pub fn run(o: &LinuxOpts) -> Res<()> {
    if !cfg!(unix) {
        return Err("demo linux runs on Linux (it builds in Docker)".into());
    }
    let root = util::root();
    let commit = util::rev_parse(&root, "HEAD")?;
    let dirty = util::is_dirty(&root);
    if dirty && !o.allow_dirty {
        return Err(
            "the working tree has uncommitted changes: commit them, or pass \
                    --allow-dirty (the package then matches no commit)"
                .into(),
        );
    }
    let table = lib_table(INSTALL_SH)?;
    let out_dir = super::absolute(
        &o.out
            .clone()
            .unwrap_or_else(|| util::target_dir().join("demo")),
    )?;
    let target_dir = super::absolute(
        &o.target_dir
            .clone()
            .unwrap_or_else(|| util::target_dir().join("linux-package")),
    )?;
    let image = ensure_image(o)?;
    let started = Instant::now();
    let exe_path = container_build(&image, &target_dir, &commit)?;
    let build_secs = started.elapsed().as_secs_f64();
    let binary = super::read(&exe_path)?;
    let mut report = vec![format!(
        "binary: {} bytes, sha256 {} (built in {image}, {build_secs:.0} s)",
        binary.len(),
        super::sha256_hex(&binary)
    )];
    report.extend(check_binary(&exe_path, &binary, &table)?);

    let version = package_version(&commit, dirty);
    let readme = super::read(&root.join("docs/demo/README-linux.md"))?;
    let notices = crate::notices::generate(TRIPLE)?;
    let entries = layout(
        binary,
        &version,
        &readme,
        &notices,
        super::macos::sample_files()?,
    );
    let items = archive_items(&entries);
    let secs: i64 = util::output(util::git(&root).args(["log", "-1", "--format=%ct", "HEAD"]))?
        .trim()
        .parse()
        .map_err(|e| format!("commit time: {e}"))?;
    let gz = tar::build_gz(&items, secs)?;
    if tar::read(&gz)? != items {
        return Err("the archive does not read back to its inputs".into());
    }
    fs::create_dir_all(&out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let tgz = out_dir.join(format!("{PACKAGE}.tar.gz"));
    fs::write(&tgz, &gz).map_err(|e| format!("{}: {e}", tgz.display()))?;
    let pkg = out_dir.join(PACKAGE);
    if pkg.exists() {
        fs::remove_dir_all(&pkg).map_err(|e| format!("{}: {e}", pkg.display()))?;
    }
    super::macos::write_tree(&pkg, &entries)?;
    report.push(format!(
        "archive: {} bytes, sha256 {}, {} entries, version {version}",
        gz.len(),
        super::sha256_hex(&gz),
        items.len()
    ));
    if let Some(sc) = shellcheck(&pkg) {
        report.push(sc?);
    }
    let mut summary = format!(
        "{PACKAGE}\ncommit {commit}{}\n{}\n",
        if dirty {
            " (with uncommitted changes)"
        } else {
            ""
        },
        report.join("\n")
    );
    let side = out_dir.join(format!("{PACKAGE}.build.txt"));
    fs::write(&side, &summary).map_err(|e| format!("{}: {e}", side.display()))?;
    for line in &report {
        println!("{line}");
    }
    println!(
        "\nwrote {}\n  try it:   {}/iridis\n  install:  {}/install.sh",
        tgz.display(),
        pkg.display(),
        pkg.display()
    );
    if o.smoke {
        let lines = smoke(o, &tgz, &out_dir)?;
        summary.push_str(&lines.join("\n"));
        summary.push('\n');
        fs::write(&side, &summary).map_err(|e| format!("{}: {e}", side.display()))?;
    }
    Ok(())
}

/// `shellcheck` on the two scripts, where it is installed: `None` without it.
fn shellcheck(pkg: &Path) -> Option<Res<String>> {
    let version = util::probe("shellcheck", &["--version"])?;
    let out = Command::new("shellcheck")
        .args(["-s", "sh"])
        .arg(pkg.join("install.sh"))
        .arg(pkg.join("uninstall.sh"))
        .output();
    Some(match out {
        Ok(o) if o.status.success() => Ok(format!(
            "shellcheck: install.sh and uninstall.sh clean ({})",
            version
                .lines()
                .find(|l| l.starts_with("version:"))
                .unwrap_or("shellcheck")
        )),
        Ok(o) => Err(format!(
            "shellcheck found problems:\n{}",
            String::from_utf8_lossy(&o.stdout)
        )),
        Err(e) => Err(format!("shellcheck: {e}")),
    })
}

// ---- Install tests in fresh containers --------------------------------------------------

/// A distribution the smoke test installs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Distro {
    /// Short name (`--distros`).
    pub name: &'static str,
    /// Docker image.
    pub image: &'static str,
    /// The package manager `install.sh` must name.
    pub manager: &'static str,
    /// Root commands run first, as on a desktop system: package lists, tar.
    pub prepare: &'static str,
    /// Installs packages non-interactively (`{}` is the package list).
    pub install: &'static str,
    /// Packages for the run itself: Xvfb, Mesa's software Vulkan (lavapipe), a font.
    pub runtime: &'static str,
    /// The test user's home folder (one has a space in it, for the scripts' quoting).
    pub home: &'static str,
    /// Whether to check the window's class and take a screenshot.
    pub window: Window,
}

/// The window check of a smoke run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    /// None (the runtime packages lack xwininfo and ImageMagick).
    Skip,
    /// The X11 class must be `dev.iridis.Iridis` and the screenshot must not be black.
    MustDraw,
    /// The class is checked; a black screenshot is reported, not failed: the software
    /// Vulkan of Mesa 22.3 and 23.2 (Debian 12, Ubuntu 22.04) under Xvfb shows the window
    /// black (ADR 1213).
    MayBeBlack,
}

/// The distributions `--smoke` uses by default, then the optional ones.
pub const DISTROS: [Distro; 5] = [
    Distro {
        name: "ubuntu-22.04",
        image: "ubuntu:22.04",
        manager: "apt",
        // desktop-file-utils first, so install.sh runs update-desktop-database.
        prepare: "apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
                  --no-install-recommends desktop-file-utils >/dev/null",
        install: "DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends {}",
        runtime: "xvfb mesa-vulkan-drivers fonts-dejavu-core x11-utils imagemagick",
        home: "/home/lx",
        window: Window::MayBeBlack,
    },
    Distro {
        name: "ubuntu-24.04",
        image: "ubuntu:24.04",
        manager: "apt",
        prepare: "apt-get update -qq",
        install: "DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends {}",
        runtime: "xvfb mesa-vulkan-drivers fonts-dejavu-core x11-utils imagemagick",
        home: "/home/lx",
        window: Window::MustDraw,
    },
    Distro {
        name: "debian-12",
        image: "debian:12",
        manager: "apt",
        prepare: "apt-get update -qq",
        install: "DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends {}",
        runtime: "xvfb mesa-vulkan-drivers fonts-dejavu-core x11-utils imagemagick",
        home: "/home/lx user",
        window: Window::MayBeBlack,
    },
    Distro {
        name: "fedora",
        image: "fedora:latest",
        manager: "dnf",
        prepare: "command -v tar >/dev/null && command -v gzip >/dev/null && command -v find >/dev/null || dnf install -y -q tar gzip findutils",
        install: "dnf install -y -q {}",
        runtime: "xorg-x11-server-Xvfb mesa-vulkan-drivers dejavu-sans-fonts xwininfo ImageMagick",
        home: "/home/lx",
        window: Window::MustDraw,
    },
    Distro {
        name: "arch",
        image: "archlinux:latest",
        manager: "pacman",
        prepare: "pacman -Sy --noconfirm --needed -q tar gzip findutils >/dev/null",
        install: "pacman -S --noconfirm --needed -q {}",
        runtime: "xorg-server-xvfb vulkan-swrast ttf-dejavu xorg-xwininfo imagemagick",
        home: "/home/lx",
        window: Window::MustDraw,
    },
];

/// The default `--smoke` set (Arch is opt-in: `--distros arch`).
pub const DEFAULT_DISTROS: [&str; 4] = ["ubuntu-22.04", "ubuntu-24.04", "debian-12", "fedora"];

/// The `<manager> …` line `install.sh` printed for the missing libraries: the manager and
/// the packages.
pub fn printed_command(output: &str) -> Option<(String, Vec<String>)> {
    for line in output.lines() {
        let Some(rest) = line.trim().strip_prefix("sudo ") else {
            continue;
        };
        let words: Vec<&str> = rest.split_whitespace().collect();
        let (manager, pkgs) = match words.as_slice() {
            ["apt", "install", p @ ..] => ("apt", p),
            ["dnf", "install", p @ ..] => ("dnf", p),
            ["pacman", "-S", "--needed", p @ ..] => ("pacman", p),
            ["zypper", "install", p @ ..] => ("zypper", p),
            _ => continue,
        };
        if !pkgs.is_empty() {
            return Some((
                manager.to_owned(),
                pkgs.iter().map(|s| (*s).to_owned()).collect(),
            ));
        }
    }
    None
}

/// Every path under the home folder, sorted, except the extracted package.
const SNAPSHOT: &str = r#"cd "$HOME" && find . -path ./Iridis-demo-linux-x86_64 -prune -o -path ./lx-next -prune -o -print | LC_ALL=C sort"#;

struct Box_ {
    name: String,
    home: String,
}

impl Box_ {
    fn exec(&self, root: bool, script: &str, timeout: Duration) -> Res<(bool, String)> {
        let mut cmd = Command::new("docker");
        cmd.arg("exec");
        if !root {
            cmd.args(["--user", "1000:1000"]);
        }
        cmd.arg("-e")
            .arg(format!("HOME={}", if root { "/root" } else { &self.home }))
            .args([
                "-e",
                "LANG=C.UTF-8",
                "-e",
                "PATH=/usr/local/bin:/usr/bin:/bin",
            ])
            .arg(&self.name)
            .args(["sh", "-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = cmd.spawn().map_err(|e| format!("docker exec: {e}"))?;
        let start = Instant::now();
        let pid = child.id();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        loop {
            if let Ok(out) = rx.recv_timeout(Duration::from_millis(200)) {
                let out = out.map_err(|e| e.to_string())?;
                let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                return Ok((out.status.success(), text));
            }
            if start.elapsed() > timeout {
                let _ = Command::new("kill").arg(pid.to_string()).status();
                return Err(format!("timed out after {} s: {script}", timeout.as_secs()));
            }
        }
    }

    fn user(&self, script: &str) -> Res<(bool, String)> {
        self.exec(false, script, Duration::from_secs(300))
    }

    fn root(&self, script: &str) -> Res<String> {
        match self.exec(true, script, Duration::from_secs(900))? {
            (true, out) => Ok(out),
            (false, out) => Err(format!("as root: {script}\n{out}")),
        }
    }
}

impl Drop for Box_ {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "-f", &self.name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Paths in `after` that `before` lacks and that are not Iridis's data folders (kept on
/// purpose) or caches other programs made (Mesa, fontconfig).
pub fn leftovers(before: &str, after: &str) -> Vec<String> {
    let before: BTreeSet<&str> = before.lines().collect();
    let kept = [
        "./.local/state/iridis",
        "./.cache",
        "./.local/state",
        "./.local",
    ];
    after
        .lines()
        .filter(|p| !before.contains(p))
        .filter(|p| {
            !kept.iter().any(|k| {
                *p == *k
                    || (k.ends_with("iridis") || *k == "./.cache")
                        && p.starts_with(&format!("{k}/"))
            })
        })
        .map(str::to_owned)
        .collect()
}

/// One distribution's run; `Ok(report lines)`.
fn smoke_one(d: &Distro, tgz: &Path, version: &str, work: &Path, shots: &Path) -> Res<Vec<String>> {
    let mut lines = Vec::new();
    let name = format!("lx-smoke-{}-{}", d.name, std::process::id());
    let _ = Command::new("docker")
        .args(["rm", "-f", &name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let mut run = Command::new("docker");
    run.args(["run", "-d", "--rm", "--name", &name, "-v"])
        .arg(format!("{}:/lx/pkg.tar.gz:ro", tgz.display()))
        .args([d.image, "sleep", "7200"]);
    util::output(&mut run).map_err(|e| format!("{}: {e}", d.name))?;
    let b = Box_ {
        name,
        home: d.home.to_owned(),
    };
    let t0 = Instant::now();
    b.root(d.prepare)?;
    let h = sh_quote(d.home);
    b.root(&format!(
        "echo 'lx:x:1000:1000::{home}:/bin/sh' >> /etc/passwd && echo 'lx:x:1000:' >> /etc/group \
         && mkdir -p {h} && chown 1000:1000 {h}",
        home = d.home
    ))?;
    let (ok, out) = b.user("cd \"$HOME\" && tar xzf /lx/pkg.tar.gz && echo extracted")?;
    if !ok {
        return Err(format!("extracting: {out}"));
    }
    let (_, before) = b.user(SNAPSHOT)?;

    // 1. No libraries: the exact command, a non-zero exit, nothing written.
    let install = "cd \"$HOME\" && ./Iridis-demo-linux-x86_64/install.sh";
    let (ok, out) = b.user(install)?;
    if ok {
        return Err(format!(
            "install.sh succeeded without the libraries:\n{out}"
        ));
    }
    let (manager, pkgs) = printed_command(&out)
        .ok_or_else(|| format!("install.sh printed no install command:\n{out}"))?;
    if manager != d.manager {
        return Err(format!(
            "install.sh named {manager}, expected {}:\n{out}",
            d.manager
        ));
    }
    let (_, after) = b.user(SNAPSHOT)?;
    if after != before {
        return Err(format!(
            "install.sh wrote files although it stopped: {:?}",
            leftovers(&before, &after)
        ));
    }
    lines.push(format!(
        "{}: without libraries: exit non-zero, printed `sudo {manager} … {}`, wrote nothing",
        d.name,
        pkgs.join(" ")
    ));

    // 2. Exactly those packages, then install.
    b.root(&d.install.replace("{}", &pkgs.join(" ")))?;
    let (ok, out) = b.user(install)?;
    if !ok {
        return Err(format!(
            "install.sh failed after installing {pkgs:?}:\n{out}"
        ));
    }
    let (_, icd) = b.user(
        "ls /usr/share/vulkan/icd.d/*.json /etc/vulkan/icd.d/*.json 2>/dev/null | head -n 1",
    )?;
    let warned = out.contains("no Vulkan driver found");
    if warned == !icd.trim().is_empty() {
        return Err(format!(
            "Vulkan warning {warned} but ICD {:?}:\n{out}",
            icd.trim()
        ));
    }
    if !out.contains("is not on your PATH") {
        return Err(format!(
            "no PATH note although ~/.local/bin is not on PATH:\n{out}"
        ));
    }
    let check = format!(
        r#"set -e
cd "$HOME"
test "$(readlink .local/bin/iridis)" = "$HOME/.local/opt/iridis/current/bin/iridis"
test "$(readlink .local/opt/iridis/current)" = {v}
test -x .local/opt/iridis/current/bin/iridis
test -x .local/opt/iridis/current/uninstall.sh
f=.local/share/applications/dev.iridis.Iridis.desktop
grep -qx 'StartupWMClass=dev.iridis.Iridis' "$f"
grep -qx "Exec=\"$HOME/.local/opt/iridis/current/bin/iridis\" %F" "$f"
grep -qx 'X-Iridis-Version={v}' "$f"
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$f"; echo validated; fi
ls -A .local/opt/iridis | tr '\n' ' '"#,
        v = sh_quote(version)
    );
    let (ok, out2) = b.user(&check)?;
    if !ok {
        return Err(format!(
            "installed layout is wrong:\n{out2}\ninstall said:\n{out}"
        ));
    }
    lines.push(format!(
        "{}: after installing exactly those packages: installed ({}Vulkan warning {}), \
         ~/.local/opt/iridis holds: {}",
        d.name,
        if out2.contains("validated") {
            "desktop-file-validate clean, "
        } else {
            ""
        },
        if warned {
            "shown, no ICD"
        } else {
            "not shown, ICD present"
        },
        out2.lines().last().unwrap_or("").trim()
    ));

    // 3. The same package again, an upgrade, and back.
    let (ok, out) = b.user(install)?;
    if !ok || !out.contains("already installed") {
        return Err(format!("reinstalling the same version:\n{out}"));
    }
    let upgrade = r#"set -e
cd "$HOME"
rm -rf lx-next && cp -R Iridis-demo-linux-x86_64 lx-next
printf '%s-next\n' "$(cat lx-next/VERSION)" > lx-next/VERSION
lx-next/install.sh >/dev/null
test "$(readlink .local/opt/iridis/current)" = "$(cat lx-next/VERSION)"
test "$(ls .local/opt/iridis | wc -l)" = 2
./Iridis-demo-linux-x86_64/install.sh | grep -m 1 installed
test "$(readlink .local/opt/iridis/current)" = "$(cat Iridis-demo-linux-x86_64/VERSION)"
test "$(ls .local/opt/iridis | wc -l)" = 2
rm -rf lx-next"#;
    let (ok, out) = b.user(upgrade)?;
    if !ok {
        return Err(format!("upgrade and downgrade:\n{out}"));
    }
    lines.push(format!(
        "{}: same version again harmless; a newer one replaced it and the older folder went \
         ({})",
        d.name,
        out.trim()
    ));

    // 4. Start it from PATH on the sample project.
    b.root(&d.install.replace("{}", d.runtime))?;
    let trace = "/tmp/lx-trace.json";
    let start = format!(
        r#"cd "$HOME"
Xvfb :99 -screen 0 1440x900x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
sleep 1
P="$HOME/Iridis-demo-linux-x86_64/sample_project"
PATH="$HOME/.local/bin:$PATH" DISPLAY=:99 IRIDIS_TRACE={trace} IRIDIS_TRACE_EXIT_AFTER=editor.file_visible \
  timeout 240 iridis "$P" "$P/lib/sample_bank.ex" >/tmp/lx-app.log 2>&1
s=$?
echo "exit $s"
[ $s = 0 ] || tail -n 30 /tmp/lx-app.log"#
    );
    let t = Instant::now();
    let (_, out) = b.exec(false, &start, Duration::from_secs(300))?;
    if !out.contains("exit 0") {
        return Err(format!("iridis did not start and quit cleanly:\n{out}"));
    }
    let local = work.join(format!("{}-trace.json", d.name));
    util::run(
        Command::new("docker")
            .args(["cp", &format!("{}:{trace}", b.name)])
            .arg(&local)
            .stdout(Stdio::null()),
        "docker cp",
    )?;
    let phases = crate::perf::e2e::read_trace(&local)?;
    let ms = |n: &str| phases.get(n).map(|ns| *ns as f64 / 1e6);
    let visible = ms("editor.file_visible")
        .ok_or("the trace has no editor.file_visible: the sample file was not shown")?;
    let renderer = crate::perf::e2e::read_renderer(&local)
        .ok()
        .flatten()
        .unwrap_or_default();
    lines.push(format!(
        "{}: `iridis` from ~/.local/bin showed sample_bank.ex and quit: first frame {:.0} ms, \
         file visible {visible:.0} ms ({:.1} s wall, {renderer})",
        d.name,
        ms("ui.first_frame").unwrap_or(f64::NAN),
        t.elapsed().as_secs_f64()
    ));

    // 5. Window class and a screenshot.
    if d.window != Window::Skip {
        let hold = r#"cd "$HOME"
P="$HOME/Iridis-demo-linux-x86_64/sample_project"
DISPLAY=:99 "$HOME/.local/bin/iridis" "$P" "$P/lib/sample_bank.ex" >/tmp/lx-hold.log 2>&1 &
pid=$!
i=0
while [ $i -lt 600 ]; do
  w=$(DISPLAY=:99 xwininfo -root -tree 2>/dev/null | grep '"dev.iridis.Iridis" "dev.iridis.Iridis"' | head -n 1)
  [ -n "$w" ] && break
  i=$((i+1)); sleep 0.1
done
echo "window: $w"
sleep 8
DISPLAY=:99 import -window root /tmp/lx-shot.png && echo "mean: $(convert /tmp/lx-shot.png -colorspace Gray -format '%[fx:mean]' info:)"
kill $pid; sleep 1; kill -9 $pid 2>/dev/null; true"#;
        let (_, out) = b.exec(false, hold, Duration::from_secs(180))?;
        let class = out
            .lines()
            .find_map(|l| l.strip_prefix("window: "))
            .filter(|w| !w.trim().is_empty())
            .ok_or_else(|| format!("no window with WM_CLASS dev.iridis.Iridis:\n{out}"))?;
        lines.push(format!("{}: window {}", d.name, class.trim()));
        let mean: f64 = out
            .lines()
            .find_map(|l| l.strip_prefix("mean: "))
            .and_then(|m| m.trim().parse().ok())
            .ok_or_else(|| format!("no screenshot:\n{out}"))?;
        // The dark theme's editor has a mean grey of about 0.1; a black screen is 0.
        let drawn = mean > 0.02;
        if !drawn && d.window == Window::MustDraw {
            return Err(format!(
                "the screenshot is black (mean grey {mean:.3}):\n{out}"
            ));
        }
        let shot = shots.join(format!("lx-{}.png", d.name));
        let _ = fs::create_dir_all(shots);
        util::run(
            Command::new("docker")
                .args(["cp", &format!("{}:/tmp/lx-shot.png", b.name)])
                .arg(&shot)
                .stdout(Stdio::null()),
            "docker cp",
        )?;
        lines.push(format!(
            "{}: screenshot {} (mean grey {mean:.3}{})",
            d.name,
            shot.display(),
            if drawn {
                ""
            } else {
                ": black; known for this Mesa's software Vulkan under Xvfb (ADR 1213)"
            }
        ));
    }

    // 6. Uninstall: nothing of Iridis left outside its data folders.
    let (ok, out) = b.user("\"$HOME/.local/opt/iridis/current/uninstall.sh\"")?;
    if !ok || !out.contains("Kept:") {
        return Err(format!("uninstall.sh:\n{out}"));
    }
    let (_, after) = b.user(SNAPSHOT)?;
    let left = leftovers(&before, &after);
    if !left.is_empty() {
        return Err(format!("left after uninstall.sh: {left:?}\n{out}"));
    }
    let named: Vec<&str> = after
        .lines()
        .filter(|p| p.to_ascii_lowercase().contains("iridis"))
        .filter(|p| !p.starts_with("./.local/state/iridis") && !p.starts_with("./.cache/iridis"))
        .collect();
    if !named.is_empty() {
        return Err(format!("Iridis files left after uninstall.sh: {named:?}"));
    }
    if !after.lines().any(|p| p == "./.local/state/iridis") {
        return Err("the data folder ~/.local/state/iridis is gone (it must be kept)".into());
    }
    lines.push(format!(
        "{}: uninstall.sh removed everything it installed; ~/.local/state/iridis kept ({:.0} s in all)",
        d.name,
        t0.elapsed().as_secs_f64()
    ));
    Ok(lines)
}

/// Installs and starts the package in fresh containers (`--distros`, default
/// [`DEFAULT_DISTROS`]) as a normal user: see `docs/demo/build-linux-locally.md`.
pub fn smoke(o: &LinuxOpts, tgz: &Path, out_dir: &Path) -> Res<Vec<String>> {
    let names: Vec<String> = match &o.distros {
        Some(s) => s
            .split(',')
            .map(|x| x.trim().to_owned())
            .filter(|x| !x.is_empty())
            .collect(),
        None => DEFAULT_DISTROS.iter().map(|s| (*s).to_owned()).collect(),
    };
    let mut distros = Vec::new();
    for n in &names {
        distros.push(DISTROS.iter().find(|d| d.name == n).ok_or_else(|| {
            format!(
                "unknown distribution {n:?}; known: {}",
                DISTROS
                    .iter()
                    .map(|d| d.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?);
    }
    let tgz = super::absolute(tgz)?;
    let items = tar::read(&super::read(&tgz)?)?;
    let version = items
        .iter()
        .find(|i| i.path == format!("{PACKAGE}/VERSION"))
        .map(|i| String::from_utf8_lossy(&i.data).trim().to_owned())
        .ok_or("the archive has no VERSION")?;
    let work = out_dir.join("lx-smoke");
    fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let mut lines = vec![format!("smoke: {} ({version})", tgz.display())];
    let mut failed = Vec::new();
    for d in distros {
        println!("smoke: {} ({}) ...", d.name, d.image);
        let shots = o
            .screenshot
            .clone()
            .unwrap_or_else(|| out_dir.to_path_buf());
        match smoke_one(d, &tgz, &version, &work, &shots) {
            Ok(l) => {
                for x in &l {
                    println!("  {x}");
                }
                lines.extend(l);
            }
            Err(e) => {
                println!("  FAILED: {e}");
                lines.push(format!("{}: FAILED: {e}", d.name));
                failed.push(d.name);
            }
        }
    }
    let _ = fs::remove_dir_all(&work);
    if failed.is_empty() {
        lines.push(format!("smoke: passed on {}", names.join(", ")));
        Ok(lines)
    } else {
        Err(format!(
            "smoke failed on {}:\n{}",
            failed.join(", "),
            lines.join("\n")
        ))
    }
}

/// Every check `demo linux` runs on the binary: the ELF rules, then the privacy scan.
pub fn check_binary(path: &Path, binary: &[u8], table: &[LibRow]) -> Res<Vec<String>> {
    let info = elf::parse(binary).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut report = check_elf(&info, binary, table).map_err(|errors| {
        format!(
            "{} failed the checks:\n  {}",
            path.display(),
            errors.join("\n  ")
        )
    })?;
    let traces = private_traces(binary, &build_identity());
    if !traces.is_empty() {
        return Err(format!(
            "{} holds the build machine's home folder or user name ({} places), e.g.:\n  {}\n\
             (a path the --remap-path-prefix / -ffile-prefix-map pairs miss)",
            path.display(),
            traces.len(),
            traces
                .iter()
                .take(5)
                .map(|(at, s)| format!("{at:#x}: {s}"))
                .collect::<Vec<_>>()
                .join("\n  ")
        ));
    }
    report.push("privacy: no home folder path or user name in the binary".into());
    Ok(report)
}

/// `demo linux-check <binary>`: the checks of `demo linux`, on any Linux binary.
pub fn check_cmd(rest: &[String]) -> Res<()> {
    let [path] = rest else {
        return Err(format!(
            "demo linux-check needs one binary\n\n{}",
            super::USAGE
        ));
    };
    let path = Path::new(path);
    let report = check_binary(path, &super::read(path)?, &lib_table(INSTALL_SH)?)?;
    println!("{}", report.join("\n"));
    Ok(())
}

/// `demo linux-smoke [<tar.gz>]`: the smoke test on a package built earlier.
pub fn smoke_cmd(o: &LinuxOpts, rest: &[String]) -> Res<()> {
    let out_dir = super::absolute(
        &o.out
            .clone()
            .unwrap_or_else(|| util::target_dir().join("demo")),
    )?;
    let tgz = match rest {
        [] => out_dir.join(format!("{PACKAGE}.tar.gz")),
        [p] => PathBuf::from(p),
        _ => {
            return Err(format!(
                "demo linux-smoke takes one archive\n\n{}",
                super::USAGE
            ));
        }
    };
    let lines = smoke(o, &tgz, &out_dir)?;
    for l in lines.iter().rev().take(1) {
        println!("{l}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Vec<LibRow> {
        lib_table(INSTALL_SH).unwrap()
    }

    #[test]
    fn install_table_is_well_formed_and_covers_the_dlopened_libraries() {
        let t = table();
        assert!(t.len() >= 5, "{t:?}");
        let names: BTreeSet<&str> = t.iter().map(|r| r.soname.as_str()).collect();
        assert_eq!(names.len(), t.len(), "duplicate rows");
        for lib in DLOPENED {
            assert!(names.contains(lib), "{lib}");
        }
        for r in &t {
            assert!(
                r.soname.starts_with("lib") && r.soname.contains(".so."),
                "{r:?}"
            );
            assert!(
                allowed(&r.soname) || DLOPENED.contains(&r.soname.as_str()),
                "{r:?}"
            );
            assert!(!BASE_LIBS.contains(&r.soname.as_str()));
        }
        assert!(lib_table("no table").is_err());
        assert!(lib_table("\nLIBS='\nlibx.so.1 a b\n'\n").is_err());
    }

    fn good_elf(needed: &[&str], glibc: &[&str]) -> (elf::Info, Vec<u8>) {
        let mut bytes = elf::tests::fake_elf(INTERP, needed, None, &[("libc.so.6", glibc)], None);
        // Names the dlopened libraries, as the real binary's strings do.
        bytes.extend_from_slice(b"\0libvulkan.so.1\0libwayland-client.so.0\0");
        (elf::parse(&bytes).unwrap(), bytes)
    }

    #[test]
    fn elf_checks_pass_a_good_binary() {
        let (i, b) = good_elf(
            &[
                "libxcb.so.1",
                "libxkbcommon.so.0",
                "libxkbcommon-x11.so.0",
                "libgcc_s.so.1",
                "libm.so.6",
                "libc.so.6",
                "ld-linux-x86-64.so.2",
            ],
            &["GLIBC_2.2.5", "GLIBC_2.35", "GLIBC_2.34"],
        );
        let r = check_elf(&i, &b, &table()).unwrap();
        assert!(r.iter().any(|l| l.contains("needs 2.35 at most")), "{r:?}");
        assert!(r.iter().any(|l| l == "debug info: none"), "{r:?}");
    }

    #[test]
    fn elf_checks_catch_new_glibc_unknown_libraries_and_linked_vulkan() {
        let (i, b) = good_elf(&["libc.so.6"], &["GLIBC_2.38"]);
        let e = check_elf(&i, &b, &table()).unwrap_err();
        assert!(e.iter().any(|x| x.contains("glibc 2.38")), "{e:?}");

        let (i, b) = good_elf(&["libc.so.6", "libssl.so.3"], &["GLIBC_2.17"]);
        let e = check_elf(&i, &b, &table()).unwrap_err();
        assert!(
            e.iter()
                .any(|x| x.contains("libssl.so.3") && x.contains("allowed")),
            "{e:?}"
        );

        // Allowed, but install.sh would not check for it.
        let (i, b) = good_elf(&["libc.so.6", "libX11.so.6"], &["GLIBC_2.17"]);
        let e = check_elf(&i, &b, &table()).unwrap_err();
        assert!(e.iter().any(|x| x.contains("LIBS table")), "{e:?}");

        let (i, b) = good_elf(&["libc.so.6", "libvulkan.so.1"], &["GLIBC_2.17"]);
        let e = check_elf(&i, &b, &table()).unwrap_err();
        assert!(e.iter().any(|x| x.contains("dlopen")), "{e:?}");

        let mut bytes = elf::tests::fake_elf(
            "/lib/ld-musl-x86_64.so.1",
            &["libc.so"],
            Some("$ORIGIN"),
            &[],
            Some(".debug_info"),
        );
        bytes.extend_from_slice(b"libvulkan.so.1 libwayland-client.so.0");
        let i = elf::parse(&bytes).unwrap();
        let e = check_elf(&i, &bytes, &table()).unwrap_err();
        for want in ["interpreter", "GLIBC_", "RUNPATH", ".debug_"] {
            assert!(e.iter().any(|x| x.contains(want)), "{want}: {e:?}");
        }
    }

    /// [`private_traces`] for `home` and `user`, with no 8.3 name.
    fn traces(bytes: &[u8], home: &str, user: &str) -> Vec<(usize, String)> {
        private_traces(bytes, &Identity::new(home, user))
    }

    #[test]
    fn private_traces_find_a_windows_profile_in_any_case_separator_and_utf16() {
        let home = r"C:\Users\First Last";
        let mut b = b"src at C:\\Users\\First Last\\.cargo\\x.rs\0".to_vec();
        b.extend_from_slice(b"also c:/users/first last/src\0");
        b.extend_from_slice(&utf16le(r"C:\Users\First Last\src\tree.c"));
        b.extend_from_slice(b"\0whoami: DESKTOP-1\\first last\0FirstLastly\0");
        let hits = traces(&b, home, "First Last");
        assert_eq!(hits.len(), 4, "{hits:?}");
        assert!(hits.windows(2).all(|w| w[0].0 < w[1].0), "in offset order");
        assert!(
            hits[2].1.contains("First Last"),
            "UTF-16 context: {:?}",
            hits[2].1
        );
        assert!(hits[3].1.contains("DESKTOP-1\\first last"));
        // The remapped form is clean.
        assert!(
            traces(
                b"/home/builder\\.cargo /cargo\\registry",
                home,
                "First Last"
            )
            .is_empty()
        );
        // A wide user name after the machine's name.
        let mut w = utf16le("user DESKTOP-1\\");
        w.extend_from_slice(&utf16le("jdoe7"));
        w.extend_from_slice(&utf16le(" x"));
        assert_eq!(traces(&w, r"C:\Users\jdoe7", "jdoe7").len(), 1);
        // Common Windows account names are not searched as words.
        assert!(traces(b"Owner of the file", r"C:\Users\Owner", "Owner").is_empty());
    }

    #[test]
    fn a_windows_user_name_that_is_a_word_counts_only_where_it_names_the_account() {
        // On main these were hits: the Windows name was searched as a word, without case.
        for (user, text) in [
            ("Mark", "E20: Mark not set"),
            ("alex", "authors = [\"Alex Crichton\"]"),
            ("Will", "Will it fit?"),
            ("Grace", "grace period"),
            ("Rust", "rust-lang/rust"),
        ] {
            let home = format!(r"C:\Users\{user}");
            assert!(traces(text.as_bytes(), &home, user).is_empty(), "{user}");
            assert!(
                traces(&utf16le(text), &home, user).is_empty(),
                "{user} wide"
            );
        }
        // Where it names the account: `whoami`, another drive, Git Bash's prompt.
        let home = r"C:\Users\Alice";
        for text in [
            "desktop-1\\alice",
            "D:\\Alice\\notes",
            "Alice@DESKTOP-1 MINGW64 ~",
        ] {
            assert_eq!(traces(text.as_bytes(), home, "Alice").len(), 1, "{text}");
            assert_eq!(
                traces(&utf16le(text), home, "Alice").len(),
                1,
                "{text} wide"
            );
        }
        // Inside a longer word, or in an e-mail address, it doesn't count.
        assert!(traces(b"x\\Alicedown", home, "Alice").is_empty());
        for text in ["<alice@example.com>", "alice@", "Alice@ host"] {
            assert!(traces(text.as_bytes(), home, "Alice").is_empty(), "{text}");
            assert!(
                traces(&utf16le(text), home, "Alice").is_empty(),
                "{text} wide"
            );
        }
        // A Unix login keeps its case and counts as a bare word (an htop row).
        assert_eq!(traces(b" mark   20   0 ", "/home/mark", "mark").len(), 1);
        assert!(traces(b"E20: Mark not set", "/home/mark", "mark").is_empty());
    }

    #[test]
    fn private_traces_find_a_windows_profile_in_a_uri_git_bash_and_its_short_name() {
        let id = Identity::with_short_home(
            r"C:\Users\First Last",
            "First Last",
            Some(r"C:\Users\FIRSTL~1"),
        );
        // On main the URI form was not found (0 hits).
        for text in [
            "file:///c%3A/Users/First%20Last/lib/x.ex",
            "file:///C:/Users/First%20Last/lib/x.ex",
            "cd /c/Users/First Last/src",
            r"TEMP=C:\Users\FIRSTL~1\AppData\Local\Temp",
            "c:/users/firstl~1/appdata",
        ] {
            let hits = private_traces(text.as_bytes(), &id);
            assert_eq!(hits.len(), 1, "{text}: {hits:?}");
            assert_eq!(private_traces(&utf16le(text), &id).len(), 1, "{text} wide");
        }
        assert!(private_traces(b"/home/builder/lib/x.ex", &id).is_empty());
        // Every form once, none repeated.
        assert_eq!(
            id.homes,
            [
                r"C:\Users\First Last",
                r"C:\\Users\\First Last",
                "C:/Users/First%20Last",
                "C%3A/Users/First%20Last",
                "/c/Users/First Last",
                "C:/Users/First Last",
                r"C:\Users\FIRSTL~1",
                r"C:\\Users\\FIRSTL~1",
                "C:/Users/FIRSTL~1",
                "C%3A/Users/FIRSTL~1",
                "/c/Users/FIRSTL~1",
            ]
        );
        // A Unix home with a space, in a URI.
        // A drive root as the profile is not searched: it would match everywhere.
        assert!(Identity::new(r"C:\", "x").homes.is_empty());
        let unix = Identity::new("/home/first last", "flast");
        assert_eq!(unix.homes, ["/home/first last", "/home/first%20last"]);
        // (`first last` has nothing the two URI spellings write differently.)
        assert_eq!(
            private_traces(b"file:///home/first%20last/x", &unix).len(),
            1
        );
    }

    /// Review of WX-02 (findings 1 and 2): a home escaped as JSON writes it, and a URI that
    /// leaves `'` unencoded (the `url` crate, Elixir), were not found for a short or common
    /// user name, which the user-name rule doesn't search.
    #[test]
    fn private_traces_find_an_escaped_home_and_a_url_crate_uri() {
        let bob = Identity::new(r"C:\Users\Bob", "Bob");
        let json = br#"{"path":"C:\\Users\\Bob\\src\\a.ex"}"#;
        assert_eq!(private_traces(json, &bob).len(), 1, "JSON-escaped");
        let ann = Identity::new(r"C:\Users\Ann O'Hara", "aoh");
        let text = b"file:///C:/Users/Ann%20O'Hara/x and file:///C:/Users/Ann%20O%27Hara/y";
        assert_eq!(private_traces(text, &ann).len(), 2, "both URI spellings");
        let unix = Identity::new("/home/ann o'hara", "aoh");
        assert_eq!(
            private_traces(b"file:///home/ann%20o'hara/x", &unix).len(),
            1
        );
    }

    #[test]
    fn short_path_is_none_for_a_missing_folder_and_off_windows() {
        assert_eq!(short_path(r"C:\No Such Folder\wx2 deep path"), None);
        assert_eq!(short_path(""), None);
    }

    #[test]
    fn identity_is_userprofile_and_username_on_windows() {
        let env = |k: &str| match k {
            "USERPROFILE" => Some(r"C:\Users\First Last".to_owned()),
            "USERNAME" => Some("First Last".to_owned()),
            "HOME" => Some("/home/alice".to_owned()),
            "USER" => Some("alice".to_owned()),
            _ => None,
        };
        assert_eq!(
            identity_from(env, true),
            (r"C:\Users\First Last".to_owned(), "First Last".to_owned())
        );
        assert_eq!(
            identity_from(env, false),
            ("/home/alice".to_owned(), "alice".to_owned())
        );
        // No user variable: the profile folder's name.
        let only_home = |k: &str| (k == "USERPROFILE").then(|| r"C:\Users\jdoe\".to_owned());
        assert_eq!(identity_from(only_home, true).1, "jdoe");
    }

    #[test]
    fn private_traces_find_the_home_folder_and_the_user_name_as_a_word() {
        let b = b"panic at /home/alice/.cargo/registry/src/x.rs\0by alice\0malice alicex\0";
        let hits = traces(b, "/home/alice", "alice");
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert!(hits[0].1.contains("/home/alice/.cargo"));
        assert!(hits[1].1.contains("by alice"));
        assert!(traces(b"/cargo/registry/src/x.rs malice", "/home/alice", "alice").is_empty());
        // Common or short names are not searched as words.
        assert!(traces(b"user root dev", "/home/dev", "dev").is_empty());
        assert!(traces(b"user root", "/root", "root").is_empty());
        assert_eq!(traces(b"x /root/y", "/root", "root").len(), 1);
    }

    #[test]
    fn desktop_entry_has_the_keys_and_placeholders_install_fills() {
        let d = desktop_template();
        assert!(d.starts_with("[Desktop Entry]\n"));
        assert!(d.ends_with('\n'));
        for line in [
            "Type=Application",
            "Name=Iridis",
            "Exec=@EXEC@ %F",
            "TryExec=@TRYEXEC@",
            "StartupWMClass=dev.iridis.Iridis",
            "X-Iridis-Version=@VERSION@",
            "X-Iridis-Installed-By=install.sh",
            "Categories=Development;IDE;",
        ] {
            assert!(d.lines().any(|l| l == line), "{line}: {d}");
        }
        // One placeholder per line: install.sh fills one per line.
        for l in d.lines() {
            assert!(l.matches('@').count() <= 2, "{l}");
        }
        // No MimeType: Iridis must not become the default for folders or text files.
        assert!(!d.contains("MimeType"));
        // The marker uninstall.sh looks for.
        assert!(INSTALL_SH.contains("MARK='X-Iridis-Installed-By=install.sh'"));
        assert!(UNINSTALL_SH.contains("MARK='X-Iridis-Installed-By=install.sh'"));
        // The app id the app gives GPUI.
        let main = fs::read_to_string(util::root().join("crates/ide-ui/src/main.rs")).unwrap();
        assert!(main.contains(&format!("app_id: Some(\"{BUNDLE_ID}\".into())")));
    }

    #[test]
    fn package_layout_modes_and_archive() {
        let sample = vec![("mix.exs".to_owned(), b"defmodule".to_vec())];
        let entries = layout(
            b"\x7fELF".to_vec(),
            "0.0.1-abc",
            b"# readme",
            "notices",
            sample,
        );
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "iridis",
                "install.sh",
                "uninstall.sh",
                "README.md",
                "THIRD-PARTY-NOTICES.txt",
                "LICENSE",
                "NOTICE",
                "VERSION",
                "share/dev.iridis.Iridis.desktop",
                "sample_project/mix.exs",
            ]
        );
        let exec: Vec<&str> = entries
            .iter()
            .filter(|e| e.mode == 0o755)
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(exec, ["iridis", "install.sh", "uninstall.sh"]);
        let items = archive_items(&entries);
        assert_eq!(items[0].path, format!("{PACKAGE}/"));
        assert!(
            items
                .iter()
                .all(|i| i.path.starts_with(&format!("{PACKAGE}/")))
        );
        assert!(
            items
                .iter()
                .any(|i| i.path == format!("{PACKAGE}/sample_project/"))
        );
        let gz = tar::build_gz(&items, 0).unwrap();
        assert_eq!(tar::read(&gz).unwrap(), items);
        assert_eq!(
            package_version("0123456789abcdef", false),
            format!("{}-0123456789ab", env!("CARGO_PKG_VERSION"))
        );
        assert!(package_version("0123", true).ends_with("-0123-dirty"));
        assert!(util::root().join("docs/demo/README-linux.md").is_file());
    }

    #[test]
    fn printed_command_is_read_back() {
        let out = "Iridis needs these libraries…\n\n  sudo apt install libxcb1 libvulkan1\n\nThen…";
        assert_eq!(
            printed_command(out),
            Some(("apt".into(), vec!["libxcb1".into(), "libvulkan1".into()]))
        );
        assert_eq!(
            printed_command("  sudo pacman -S --needed wayland\n")
                .unwrap()
                .0,
            "pacman"
        );
        assert_eq!(
            printed_command("  sudo dnf install mesa-vulkan-drivers")
                .unwrap()
                .1,
            ["mesa-vulkan-drivers"]
        );
        assert!(printed_command("nothing here").is_none());
    }

    #[test]
    fn leftovers_ignore_data_folders_and_caches_only() {
        let before = ".\n./.profile\n";
        let after = ".\n./.profile\n./.local\n./.local/state\n./.local/state/iridis\n\
                     ./.local/state/iridis/logs\n./.cache\n./.cache/mesa_shader_cache\n";
        assert!(leftovers(before, after).is_empty());
        let after =
            format!("{after}./.local/bin\n./.local/share/applications/dev.iridis.Iridis.desktop\n");
        assert_eq!(
            leftovers(before, &after),
            [
                "./.local/bin",
                "./.local/share/applications/dev.iridis.Iridis.desktop"
            ]
        );
    }

    #[test]
    fn scripts_parse_and_pass_shellcheck_where_installed() {
        for (name, text) in [("install.sh", INSTALL_SH), ("uninstall.sh", UNINSTALL_SH)] {
            assert!(text.starts_with("#!/bin/sh\n"), "{name}");
            assert!(text.contains("\nset -eu\n"), "{name}");
            assert!(
                !text.contains("sudo rm") && !text.contains("\nsudo "),
                "{name} must not use sudo"
            );
            let dir = util::target_dir().join("xtask-test-demo-linux");
            let _ = fs::create_dir_all(&dir);
            let p = dir.join(name);
            fs::write(&p, text).unwrap();
            let st = Command::new("sh").arg("-n").arg(&p).status().unwrap();
            assert!(st.success(), "{name}: sh -n");
            if util::probe("shellcheck", &["--version"]).is_some() {
                let o = Command::new("shellcheck")
                    .args(["-s", "sh"])
                    .arg(&p)
                    .output()
                    .unwrap();
                assert!(
                    o.status.success(),
                    "{name}: {}",
                    String::from_utf8_lossy(&o.stdout)
                );
            }
        }
    }
}
