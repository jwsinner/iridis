//! `cargo xtask demo …`: build the Windows demo package, natively on Windows or cross-built on
//! Linux, without hosted CI (ADRs 0280 and 1233, docs/demo/build-windows-locally.md), the
//! macOS app on a Mac (`demo macos`, ADR 0374, docs/demo/build-macos-locally.md), and the
//! Linux `.tar.gz` with an install script (`demo linux`, ADRs 1210-1213,
//! docs/demo/build-linux-locally.md).
//!
//! On Windows, `demo windows` is a plain MSVC release build: gpui's build script compiles its
//! D3D11 shaders with the Windows SDK's `fxc.exe` (`msvc.rs`). On Linux there is no `fxc.exe`,
//! so the build script takes the precompiled `.cso` files committed under
//! `xtask/assets/d3d11-shaders/` (`GPUI_SHADERS_DIR`; extracted with `demo shaders` from an exe
//! built on Windows), and `cargo xwin` cross-builds in a Docker image made from
//! `xtask/docker/windows-cross.Dockerfile`. Both check the exe and zip it the way `demo.yml`
//! did.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::util::{self, Res};

pub mod dxbc;
pub mod elf;
pub mod linux;
pub mod macos;
pub mod msvc;
pub mod pe;
pub mod tar;
pub mod zip;

/// Usage of `cargo xtask demo`.
pub const USAGE: &str = "usage: cargo xtask demo <command>

  windows [opts]
        build iridis.exe (release, x86_64-pc-windows-msvc), check it and package
        Iridis-demo-windows-x86_64.zip with the README, notices and sample project.
        On Windows: a native MSVC build (needs rustup and Visual Studio Build Tools with
        \"Desktop development with C++\"). On Linux: a cross-build with cargo xwin in Docker
        (needs Docker and rustup; the image is built on first use)
      --target-dir <dir>     cargo target dir (default target, or target/xwin on Linux)
      --out <dir>            where the zip goes (default target/demo)
      --reference <exe>      also compare imports, size, manifest and shaders with this exe
      --allow-dirty          package uncommitted changes (the zip is then not one commit)
    Linux only:
      --shaders <dir>        precompiled .cso files
                             (default xtask/assets/d3d11-shaders/<renderer>-<version>)
      --shaders-from <exe>   extract them first from this exe into that dir
      --image <name>         build image (default: built from xtask/docker/windows-cross.Dockerfile)
      --host                 run cargo xwin on the host instead of in Docker
  shaders --from <exe> [--out <dir>]
        extract the 16 D3D11 shaders of gpui_renderer_d3d11 from a Windows-built iridis.exe
        into <dir> (default xtask/assets/d3d11-shaders/<renderer>-<version>); needed only
        when the gpui pin moves
  check <exe> [--shaders <dir>] [--reference <exe>]
        the checks `windows` runs on its output, for any exe
  macos [opts]          (on a Mac)
        release-build Iridis.app for this Mac, ad-hoc sign it and package
        Iridis-demo-macos-<arch>.zip with the README, notices and sample project
      --arch arm64|x86_64|universal   default: this Mac's architecture
      --runtime-shaders      no Xcode: GPUI compiles its Metal shaders at app startup
      --smoke                start the built app once and wait for the sample file
      --out <dir>            where the package goes (default target/demo)
      --allow-dirty          package uncommitted changes
  linux [opts]          (on Linux, with Docker)
        release-build iridis in an Ubuntu 22.04 container (glibc 2.35), check it and package
        Iridis-demo-linux-x86_64.tar.gz with install.sh, uninstall.sh, the README, notices
        and sample project
      --smoke                then install and start it in fresh containers (see linux-smoke)
      --target-dir <dir>     cargo target dir for the container build
                             (default target/linux-package)
      --image <name>         build image (default: built from xtask/docker/linux-package.Dockerfile)
      --out <dir>            where the package goes (default target/demo)
      --allow-dirty          package uncommitted changes
  linux-check <binary>
        the checks `linux` runs on its binary (glibc, libraries, debug info, privacy)
  linux-smoke [<tar.gz>] [opts]
        install the package as a normal user in fresh containers: no libraries (the exact
        install command, nothing written), exactly those packages, install, reinstall,
        upgrade, start on the sample project under Xvfb + lavapipe, uninstall
      --distros a,b          ubuntu-22.04,ubuntu-24.04,debian-12,fedora (default), arch
      --screenshots <dir>    where the Ubuntu screenshots lx-<distro>.png go (default <out>)
      --out <dir>            where to find the package (default target/demo)

See docs/demo/build-windows-locally.md, build-macos-locally.md and build-linux-locally.md.";

const TARGET: &str = "x86_64-pc-windows-msvc";
const ZIP_NAME: &str = "Iridis-demo-windows-x86_64.zip";

/// Parsed options of the `demo` subcommands.
#[derive(Default)]
pub struct Opts {
    /// `--from` / `--shaders-from`.
    pub from: Option<PathBuf>,
    /// `--out`.
    pub out: Option<PathBuf>,
    /// `--shaders`.
    pub shaders: Option<PathBuf>,
    /// `--target-dir`.
    pub target_dir: Option<PathBuf>,
    /// `--image`.
    pub image: Option<String>,
    /// `--host`.
    pub host: bool,
    /// `--reference`.
    pub reference: Option<PathBuf>,
    /// `--allow-dirty`.
    pub allow_dirty: bool,
    /// `--arch` (macos).
    pub arch: Option<String>,
    /// `--runtime-shaders` (macos).
    pub runtime_shaders: bool,
    /// `--smoke` (macos, linux).
    pub smoke: bool,
    /// `--distros` (linux).
    pub distros: Option<String>,
    /// `--screenshots` (linux).
    pub screenshot: Option<PathBuf>,
    /// Positional arguments.
    pub rest: Vec<String>,
}

/// Runs `cargo xtask demo <sub>`.
pub fn cmd(sub: &str, o: Opts) -> Res<()> {
    match sub {
        "shaders" => {
            let from = o.from.ok_or("demo shaders needs --from <exe>")?;
            let out = o.out.unwrap_or_else(default_shaders_dir);
            check_renderer_source()?;
            extract(&from, &out)
        }
        "windows" => windows(o),
        "macos" => {
            if !o.rest.is_empty() {
                return Err(format!("unexpected arguments: {:?}\n\n{USAGE}", o.rest));
            }
            macos::run(&macos::MacOpts {
                arch: match &o.arch {
                    Some(a) => macos::Arch::parse(a)?,
                    None => macos::Arch::host(),
                },
                runtime_shaders: o.runtime_shaders,
                smoke: o.smoke,
                out: o.out,
                allow_dirty: o.allow_dirty,
            })
        }
        "linux-check" => linux::check_cmd(&o.rest),
        "linux" | "linux-smoke" => {
            let lo = linux::LinuxOpts {
                smoke: o.smoke,
                distros: o.distros.clone(),
                target_dir: o.target_dir.clone(),
                out: o.out.clone(),
                image: o.image.clone(),
                allow_dirty: o.allow_dirty,
                screenshot: o.screenshot.clone(),
            };
            if sub == "linux-smoke" {
                linux::smoke_cmd(&lo, &o.rest)
            } else if !o.rest.is_empty() {
                Err(format!("unexpected arguments: {:?}\n\n{USAGE}", o.rest))
            } else {
                linux::run(&lo)
            }
        }
        "check" => {
            let [exe] = o.rest.as_slice() else {
                return Err(format!("demo check needs one exe\n\n{USAGE}"));
            };
            let shaders = load_shader_dir(&o.shaders.unwrap_or_else(default_shaders_dir))?;
            check(
                Path::new(exe),
                &shaders,
                ShaderRule::Exact,
                o.reference.as_deref(),
            )
            .map(|r| println!("{r}"))
        }
        _ => Err(USAGE.into()),
    }
}

/// Where the committed shader folders live, relative to the repository root.
pub const SHADER_ASSETS: &str = "xtask/assets/d3d11-shaders";

/// The committed `.cso` files for the pinned renderer.
fn default_shaders_dir() -> PathBuf {
    util::root().join(SHADER_ASSETS).join(shader_folder_name())
}

fn shader_folder_name() -> String {
    format!("{}-{}", dxbc::RENDERER, dxbc::RENDERER_VERSION)
}

/// What to do when ide-ui's Windows build no longer uses the renderer the shader table and
/// the committed `.cso` files were made for (a gpui pin change).
fn pin_change_help(found: &str) -> String {
    format!(
        "ide-ui's Windows build now uses {found}, but the shader table in \
         xtask/src/demo/dxbc.rs and the shaders in {SHADER_ASSETS}/{} are for {} {}. \
         To update them (once per gpui pin):\n\
         \x20 1. In xtask/src/demo/dxbc.rs, set RENDERER_VERSION and SHADERS_HLSL_SHA256 \
         (the SHA-256 of the new crate's src/shaders.hlsl), and update SPECS if its modules \
         or resources changed.\n\
         \x20 2. On Windows, run `cargo xtask demo windows --allow-dirty`: fxc compiles the \
         new shaders and the check maps them onto the new table.\n\
         \x20 3. Run `cargo xtask demo shaders --from \
         target\\x86_64-pc-windows-msvc\\release\\iridis.exe` (on Windows or Linux): it writes \
         {SHADER_ASSETS}/<renderer>-<new version>/. Move the README.md across, delete the \
         old folder and commit.\n\
         See docs/demo/build-windows-locally.md, \"When the gpui pin moves\".",
        shader_folder_name(),
        dxbc::RENDERER,
        dxbc::RENDERER_VERSION,
    )
}

/// The first line of `cargo tree -i <renderer>` must name the pinned version.
fn check_renderer_line(first_line: &str) -> Res<()> {
    let want = format!("{} v{}", dxbc::RENDERER, dxbc::RENDERER_VERSION);
    if first_line.trim() == want {
        Ok(())
    } else {
        let found = match first_line.trim() {
            "" => format!("no {}", dxbc::RENDERER),
            l => l.to_owned(),
        };
        Err(pin_change_help(&found))
    }
}

/// The renderer's `shaders.hlsl` must be the one the table was written for.
fn check_hlsl_hash(path: &Path, got: &str) -> Res<()> {
    if got == dxbc::SHADERS_HLSL_SHA256 {
        Ok(())
    } else {
        Err(pin_change_help(&format!(
            "a {} {} whose {} has SHA-256 {got} (the table expects {})",
            dxbc::RENDERER,
            dxbc::RENDERER_VERSION,
            path.display(),
            dxbc::SHADERS_HLSL_SHA256
        )))
    }
}

fn read(path: &Path) -> Res<Vec<u8>> {
    fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().fold(String::new(), |mut s, x| {
        use std::fmt::Write as _;
        let _ = write!(s, "{x:02x}");
        s
    })
}

fn absolute(p: &Path) -> Res<PathBuf> {
    std::path::absolute(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// The renderer that ide-ui links on Windows must be the one the shader table describes:
/// same crate, version and `shaders.hlsl` bytes, and no other D3D11 renderer in the tree.
fn check_renderer_source() -> Res<()> {
    let root = util::root();
    let tree = |pkg: &str| {
        util::output(
            util::cargo()
                .current_dir(&root)
                .args(["tree", "--locked", "-e", "normal", "--target", TARGET])
                .args(["-p", "ide-ui", "-i", pkg]),
        )
    };
    // `cargo tree -i` fails when the package is not in the graph at all.
    let ours = tree(dxbc::RENDERER).unwrap_or_default();
    check_renderer_line(ours.lines().next().unwrap_or(""))?;
    let want = format!("{} v{}", dxbc::RENDERER, dxbc::RENDERER_VERSION);
    if !tree("gpui-fast-d3d11")?.trim().is_empty() {
        return Err(
            "ide-ui's Windows build links gpui-fast-d3d11, whose shaders the table does \
                    not describe"
                .into(),
        );
    }
    let meta = util::output(
        util::cargo()
            .current_dir(&root)
            .args(["metadata", "--locked", "--format-version", "1"])
            .args(["--filter-platform", TARGET]),
    )?;
    let meta: serde_json::Value = serde_json::from_str(&meta).map_err(|e| e.to_string())?;
    let manifest = meta["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["name"] == dxbc::RENDERER && p["version"] == dxbc::RENDERER_VERSION)
        .and_then(|p| p["manifest_path"].as_str())
        .ok_or_else(|| format!("{want} is not in cargo metadata"))?;
    let hlsl = Path::new(manifest).with_file_name("src/shaders.hlsl");
    check_hlsl_hash(&hlsl, &sha256_hex(&read(&hlsl)?))
}

fn print_mapping(m: &dxbc::Mapping, distinct: usize) {
    for line in &m.report {
        println!("  {line}");
    }
    println!(
        "  {} names from {distinct} distinct blobs ({} identical by source); file order {} \
         shader_bytes() order",
        m.files.len(),
        dxbc::IDENTICAL
            .iter()
            .map(|(a, b)| format!("{a} = {b}"))
            .collect::<Vec<_>>()
            .join(", "),
        if m.in_source_order {
            "matches"
        } else {
            "differs from"
        }
    );
}

fn distinct_blobs(shaders: &[dxbc::Shader]) -> usize {
    shaders
        .iter()
        .map(|s| &s.bytes)
        .collect::<BTreeSet<_>>()
        .len()
}

/// `demo shaders`: exe → 16 verified `.cso` files plus `SHA256SUMS`.
fn extract(exe: &Path, out: &Path) -> Res<()> {
    let bytes = read(exe)?;
    let shaders = dxbc::scan(&bytes)?;
    let m = dxbc::map(&shaders)?;
    println!("{} ({}):", exe.display(), sha256_hex(&bytes));
    print_mapping(&m, distinct_blobs(&shaders));
    fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut sums = format!(
        "# {} {} shaders, extracted by `cargo xtask demo shaders` from\n# {} (sha256 {})\n",
        dxbc::RENDERER,
        dxbc::RENDERER_VERSION,
        exe.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        sha256_hex(&bytes)
    );
    for (name, data) in &m.files {
        let path = out.join(name);
        fs::write(&path, data).map_err(|e| format!("{}: {e}", path.display()))?;
        sums.push_str(&format!("{}  {name}\n", sha256_hex(data)));
    }
    fs::write(out.join("SHA256SUMS"), sums).map_err(|e| e.to_string())?;
    println!("wrote {} shaders to {}", m.files.len(), out.display());
    Ok(())
}

/// Reads and re-verifies a `GPUI_SHADERS_DIR`: each file must be the shader its name says.
fn load_shader_dir(dir: &Path) -> Res<BTreeMap<String, Vec<u8>>> {
    let mut shaders = Vec::new();
    let mut files = BTreeMap::new();
    for spec in &dxbc::SPECS {
        let name = spec.file_name();
        let data = read(&dir.join(&name)).map_err(|e| {
            format!(
                "{e}\n(the committed shaders are in {SHADER_ASSETS}/{}; for another folder, \
                 run `cargo xtask demo shaders --from <Windows-built iridis.exe> --out <dir>`)",
                shader_folder_name()
            )
        })?;
        let s = dxbc::parse(&data, 0).map_err(|e| format!("{name}: {e}"))?;
        if s.bytes.len() != data.len() {
            return Err(format!("{name}: trailing bytes after the DXBC container"));
        }
        shaders.push(s);
        files.insert(name, data);
    }
    let sums = dir.join("SHA256SUMS");
    if sums.is_file() {
        let text = String::from_utf8_lossy(&read(&sums)?).into_owned();
        verify_sums(&text, &files).map_err(|e| format!("{}: {e}", sums.display()))?;
    }
    let m = dxbc::map(&shaders)?;
    if m.files != files {
        let wrong: Vec<_> = files
            .iter()
            .filter(|(n, d)| m.files.get(*n) != Some(*d))
            .map(|(n, _)| n.as_str())
            .collect();
        return Err(format!(
            "{}: these files hold another shader than their name says: {}",
            dir.display(),
            wrong.join(", ")
        ));
    }
    Ok(files)
}

/// Checks `files` against a `SHA256SUMS` text (`<hex>  <name>` lines, `#` comments, LF or
/// CRLF): every file must be listed with its hash, and every listed name must be a file.
fn verify_sums(text: &str, files: &BTreeMap<String, Vec<u8>>) -> Res<()> {
    let mut listed = BTreeMap::new();
    for line in text.lines().map(str::trim_end) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (hash, name) = line
            .split_once("  ")
            .or_else(|| line.split_once(" *"))
            .ok_or_else(|| format!("not a `<sha256>  <name>` line: {line:?}"))?;
        listed.insert(name.trim().to_owned(), hash.trim().to_ascii_lowercase());
    }
    let mut wrong = Vec::new();
    for (name, data) in files {
        match listed.get(name) {
            Some(h) if *h == sha256_hex(data) => {}
            Some(_) => wrong.push(format!("{name} (hash differs)")),
            None => wrong.push(format!("{name} (not listed)")),
        }
    }
    wrong.extend(
        listed
            .keys()
            .filter(|n| !files.contains_key(*n))
            .map(|n| format!("{n} (listed, not a shader file)")),
    );
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the shader files do not match their checksums: {}. If git converted their line \
             endings, check them out again (`git checkout -- {SHADER_ASSETS}`).",
            wrong.join(", ")
        ))
    }
}

/// How the embedded shaders are compared with the expected ones in [`check`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ShaderRule {
    /// They must be the bytes given (`GPUI_SHADERS_DIR` of a cross-build): an error otherwise.
    Exact,
    /// They were compiled by this build's fxc: they must map onto the table, and a difference
    /// from the committed files is a warning.
    Compiled,
}

/// Checks a Windows exe; returns a report, or fails on anything that would make it unusable.
fn check(
    exe: &Path,
    shaders: &BTreeMap<String, Vec<u8>>,
    rule: ShaderRule,
    reference: Option<&Path>,
) -> Res<String> {
    let bytes = read(exe)?;
    let mut report = Vec::new();
    let mut errors = Vec::new();
    let info = pe::parse(&bytes).map_err(|e| format!("{}: {e}", exe.display()))?;
    report.push(format!(
        "PE: machine {:#06x}, magic {:#x}, subsystem {} ({} bytes, sha256 {})",
        info.machine,
        info.magic,
        info.subsystem,
        bytes.len(),
        sha256_hex(&bytes)
    ));
    if info.machine != pe::MACHINE_AMD64 {
        errors.push(format!("machine {:#x} is not x86-64", info.machine));
    }
    if info.subsystem != pe::SUBSYSTEM_GUI {
        errors.push(format!(
            "subsystem {} is not Windows GUI (2)",
            info.subsystem
        ));
    }
    let dlls: BTreeSet<&str> = info
        .imports
        .iter()
        .chain(&info.delay_imports)
        .map(String::as_str)
        .collect();
    report.push(format!(
        "imports ({}): {}",
        dlls.len(),
        dlls.iter().copied().collect::<Vec<_>>().join(" ")
    ));
    let traces = linux::private_traces(&bytes, &linux::build_identity());
    if !traces.is_empty() {
        // A warning only: the cross-build remaps the paths it knows (ADR 1211); a trace here
        // is one it missed.
        report.push(format!(
            "WARNING privacy: holds this machine's home folder or user name ({} places, e.g. {})",
            traces.len(),
            traces[0].1
        ));
    }
    let debug: Vec<_> = dlls.iter().filter(|d| pe::DEBUG_CRT.contains(d)).collect();
    if !debug.is_empty() {
        errors.push(format!("imports the debug CRT: {debug:?}"));
    }
    let embedded = dxbc::scan(&bytes)?;
    match dxbc::map(&embedded) {
        Ok(m) if &m.files == shaders => report.push(format!(
            "shaders: {} DXBC blobs embedded, all 16 names byte-identical to {}",
            embedded.len(),
            match rule {
                ShaderRule::Exact => "GPUI_SHADERS_DIR",
                ShaderRule::Compiled => "the committed fxc output",
            }
        )),
        Ok(m) if rule == ShaderRule::Compiled => report.push(format!(
            "shaders: {} DXBC blobs embedded and mapped onto the 16 names; WARNING {} differ \
             from the committed files (another fxc, or no files for this pin yet)",
            embedded.len(),
            m.files
                .iter()
                .filter(|(n, d)| shaders.get(*n) != Some(*d))
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
        Ok(m) => errors.push(format!(
            "embedded shaders differ from GPUI_SHADERS_DIR: {}",
            m.files
                .iter()
                .filter(|(n, d)| shaders.get(*n) != Some(*d))
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
        Err(e) => errors.push(format!("embedded shaders: {e}")),
    }
    // gpui's build script embeds resources/windows/gpui.manifest.xml (embed-resource, which
    // fails the build if it can't): per-monitor DPI awareness, Common Controls 6, asInvoker.
    let manifest = app_manifest(&bytes);
    match manifest {
        Some(m) if m.windows(12).any(|w| w == b"PerMonitorV2") => report.push(format!(
            "manifest: embedded ({} bytes, PerMonitorV2, Common-Controls 6.0)",
            m.len()
        )),
        _ => errors.push("no application manifest with PerMonitorV2 DPI awareness".into()),
    }
    if let Some(r) = reference {
        let rb = read(r)?;
        let ri = pe::parse(&rb).map_err(|e| format!("{}: {e}", r.display()))?;
        let rdlls: BTreeSet<&str> = ri
            .imports
            .iter()
            .chain(&ri.delay_imports)
            .map(String::as_str)
            .collect();
        let added: Vec<_> = dlls.difference(&rdlls).copied().collect();
        let removed: Vec<_> = rdlls.difference(&dlls).copied().collect();
        report.push(if added.is_empty() && removed.is_empty() {
            format!("reference: same {} DLLs as {}", rdlls.len(), r.display())
        } else {
            format!(
                "reference: WARNING DLL set differs from {}: added {added:?}, removed {removed:?}",
                r.display()
            )
        });
        let ratio = bytes.len() as f64 / rb.len() as f64;
        report.push(format!(
            "reference: size {} vs {} bytes ({:.2}x){}",
            bytes.len(),
            rb.len(),
            ratio,
            if (0.5..=2.0).contains(&ratio) {
                ""
            } else {
                " WARNING outside 0.5x-2x"
            }
        ));
        let rs = dxbc::scan(&rb)?;
        match dxbc::map(&rs) {
            Ok(m) if &m.files == shaders => {
                report.push("reference: its shaders are byte-identical to ours".into());
            }
            Ok(_) => report.push("reference: WARNING its shaders differ from ours".into()),
            Err(e) => report.push(format!("reference: WARNING its shaders do not map: {e}")),
        }
        report.push(if app_manifest(&rb) == manifest {
            "reference: same application manifest".into()
        } else {
            "reference: WARNING application manifest differs".into()
        });
        if ri.subsystem != info.subsystem || ri.machine != info.machine {
            report.push("reference: WARNING machine or subsystem differs".into());
        }
    }
    if errors.is_empty() {
        Ok(report.join("\n"))
    } else {
        Err(format!(
            "{} failed the checks:\n  {}\n{}",
            exe.display(),
            errors.join("\n  "),
            report.join("\n")
        ))
    }
}

/// The embedded side-by-side manifest (`<assembly …>…</assembly>`), if any.
fn app_manifest(exe: &[u8]) -> Option<&[u8]> {
    let start = b"<assembly xmlns=\"urn:schemas-microsoft-com:asm.v1\"";
    let end = b"</assembly>";
    let i = exe.windows(start.len()).position(|w| w == start)?;
    let len = exe[i..].windows(end.len()).position(|w| w == end)?;
    Some(&exe[i..i + len + end.len()])
}

/// The user's home folder: `HOME` on Unix; `USERPROFILE` on Windows, where cargo and rustup
/// put `.cargo` and `.rustup` (Git Bash may set `HOME` too, in its own form).
fn home() -> Res<PathBuf> {
    home_from(|k| std::env::var_os(k), cfg!(windows))
}

fn home_from(get: impl Fn(&str) -> Option<std::ffi::OsString>, windows: bool) -> Res<PathBuf> {
    let keys: &[&str] = if windows {
        &["USERPROFILE", "HOME"]
    } else {
        &["HOME"]
    };
    keys.iter()
        .find_map(|k| get(k).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .ok_or_else(|| format!("{} is not set", keys[0]))
}

/// `CARGO_ENCODED_RUSTFLAGS` for the remap pairs: one `--remap-path-prefix` per pair, split by
/// 0x1f, so paths with spaces (`C:\Users\First Last`) stay one argument.
fn remap_rustflags(maps: &[(PathBuf, &str)]) -> String {
    maps.iter()
        .map(|(from, to)| format!("--remap-path-prefix={}={to}", from.display()))
        .collect::<Vec<_>>()
        .join("\x1f")
}

/// Makes sure the pinned toolchain has the Rust standard library for [`TARGET`], adding it
/// with `rustup target add` (printing what it does) when it is missing. `rustup` is the
/// program to run; it runs in the repository root, so `rust-toolchain.toml` picks the
/// toolchain. Returns whether it added the target.
fn ensure_target(rustup: &std::ffi::OsStr, root: &Path) -> Res<bool> {
    let installed = util::output(Command::new(rustup).current_dir(root).args([
        "target",
        "list",
        "--installed",
    ]))
    .map_err(|e| {
        format!(
            "{e}\nrustup is needed to build the Windows demo (https://rustup.rs); \
             the toolchain comes from rust-toolchain.toml"
        )
    })?;
    if installed.lines().any(|l| l.trim() == TARGET) {
        return Ok(false);
    }
    println!(
        "the pinned toolchain has no {TARGET} standard library: running \
         `rustup target add {TARGET}` (once)"
    );
    util::run(
        Command::new(rustup)
            .current_dir(root)
            .args(["target", "add", TARGET]),
        "rustup target add",
    )?;
    Ok(true)
}

fn env_dir(var: &str, default: impl FnOnce() -> Res<PathBuf>) -> Res<PathBuf> {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => Ok(PathBuf::from(v)),
        _ => default(),
    }
}

/// The `cargo xwin build` that `demo.yml`'s `cargo build --release -p ide-ui` becomes.
fn xwin_args() -> [&'static str; 8] {
    [
        "xwin",
        "build",
        "--release",
        "--locked",
        "--target",
        TARGET,
        "-p",
        "ide-ui",
    ]
}

/// The cross-build image's Dockerfile, relative to the repository root.
pub const CROSS_DOCKERFILE: &str = "xtask/docker/windows-cross.Dockerfile";
/// The cross-build image's name; the tag is a hash of the Dockerfile.
pub const CROSS_IMAGE_NAME: &str = "iridis-windows-cross";

/// The MSVC CRT and Windows SDK cargo-xwin downloads (ADR 1237): the ones the published
/// zip was built with (its cache's `xwin/DONE`). Without them it takes the newest in
/// Visual Studio 17's manifest, and a fresh machine builds a different exe.
const XWIN_PINS: [(&str, &str); 3] = [
    ("XWIN_VERSION", "17"),
    ("XWIN_CRT_VERSION", "14.44.17.14"),
    ("XWIN_SDK_VERSION", "10.0.26100"),
];

/// Versions named in a cargo-xwin cache's `xwin/DONE` (the packages it unpacked):
/// `(CRT versions, SDK versions)`.
fn xwin_cache_versions(done: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut crt, mut sdk) = (BTreeSet::new(), BTreeSet::new());
    for w in done.split_whitespace() {
        if let Some(v) = w.strip_prefix("Microsoft.VC.")
            && let Some((v, _)) = v.split_once(".CRT.")
        {
            crt.insert(v.to_owned());
        }
        for p in ["Win11SDK_", "Win10SDK_"] {
            if let Some((v, _)) = w.strip_prefix(p).and_then(|v| v.split_once('_')) {
                sdk.insert(v.to_owned());
            }
        }
    }
    (crt, sdk)
}

/// cargo-xwin downloads nothing once its cache has `xwin/DONE`, whatever versions are
/// asked for, so a cache of other versions would build a different exe without a word.
/// `done` is that file's text, `None` if there is none (the pinned versions are then
/// downloaded).
fn check_xwin_cache(done: Option<&str>, cache: &Path) -> Res<()> {
    let Some(done) = done else {
        return Ok(());
    };
    let (crt, sdk) = xwin_cache_versions(done);
    let (want_crt, want_sdk) = (XWIN_PINS[1].1, XWIN_PINS[2].1);
    if crt.contains(want_crt) && sdk.contains(want_sdk) {
        return Ok(());
    }
    let list = |s: &BTreeSet<String>| {
        if s.is_empty() {
            "none named".to_owned()
        } else {
            s.iter().cloned().collect::<Vec<_>>().join(", ")
        }
    };
    Err(format!(
        "the cargo-xwin cache {} holds MSVC CRT {} and Windows SDK {}, not the pinned CRT \
         {want_crt} and SDK {want_sdk} (ADR 1237); cargo-xwin would use it as it is and \
         build a different exe. Set XWIN_CACHE_DIR to an empty folder (about 1.2 GB is \
         downloaded into it), or move {} aside.",
        cache.display(),
        list(&crt),
        list(&sdk),
        cache.join("xwin").display()
    ))
}

/// The Docker cross-build runs this machine's rustup toolchain in a Linux container, and
/// the image's cargo-xwin is its x86_64 release binary: anything else would fail with an
/// obscure `exec format error` well into the run.
fn check_cross_host(os: &str, arch: &str, own_image: bool) -> Res<()> {
    if os != "linux" {
        return Err(format!(
            "the Docker cross-build runs this machine's rustup toolchain inside a Linux \
             container, so it needs a Linux machine, not {os}. Build the zip on Windows \
             (`cargo xtask demo windows` there, docs/demo/README-windows.md) or on an x86_64 \
             Linux machine, or pass --host to run cargo-xwin and LLVM installed here."
        ));
    }
    if arch != "x86_64" && !own_image {
        return Err(format!(
            "the build image runs cargo-xwin 0.25.0's x86_64 release binary, and this machine \
             is {arch}; only the x86_64 download is pinned (ADR 1237). Build on an x86_64 \
             Linux machine or on Windows, or pass --host with cargo-xwin installed here \
             (`cargo install --locked cargo-xwin@0.25.0`)."
        ));
    }
    Ok(())
}

fn cross_build(o: &Opts, target_dir: &Path, shaders: &Path, commit: &str) -> Res<PathBuf> {
    if !o.host {
        check_cross_host(
            std::env::consts::OS,
            std::env::consts::ARCH,
            o.image.is_some(),
        )?;
    }
    let root = util::root();
    let home = home()?;
    let cargo_home = env_dir("CARGO_HOME", || Ok(home.join(".cargo")))?;
    let rustup_home = env_dir("RUSTUP_HOME", || Ok(home.join(".rustup")))?;
    let xwin_cache = env_dir("XWIN_CACHE_DIR", || Ok(home.join(".cache/cargo-xwin")))?;
    let done = fs::read_to_string(xwin_cache.join("xwin/DONE")).ok();
    check_xwin_cache(done.as_deref(), &xwin_cache)?;
    println!(
        "MSVC CRT {} and Windows SDK {} (pinned){}",
        XWIN_PINS[1].1,
        XWIN_PINS[2].1,
        if done.is_some() {
            ", already in the cargo-xwin cache"
        } else {
            ": cargo-xwin downloads them (about 1.2 GB, once)"
        }
    );
    fs::create_dir_all(target_dir).map_err(|e| format!("{}: {e}", target_dir.display()))?;
    fs::create_dir_all(&xwin_cache).map_err(|e| format!("{}: {e}", xwin_cache.display()))?;
    // Build-machine paths → neutral ones, as the Linux build does (ADR 1211), so the exe
    // holds no home folder or user name. cargo-xwin adds its own flags to these.
    let maps = linux::remaps(&home, &cargo_home, &rustup_home, &root, target_dir);
    // clang-cl takes clang's own flags behind `/clang:` (C code records __FILE__).
    let cflags: Vec<String> = maps
        .iter()
        .map(|(from, to)| format!("/clang:-ffile-prefix-map={}={to}", from.display()))
        .collect();
    let env: Vec<(&str, PathBuf)> = vec![
        ("CARGO_TARGET_DIR", target_dir.to_path_buf()),
        ("GPUI_SHADERS_DIR", shaders.to_path_buf()),
        ("XWIN_CACHE_DIR", xwin_cache.clone()),
        ("CARGO_ENCODED_RUSTFLAGS", remap_rustflags(&maps).into()),
        ("CFLAGS", cflags.join(" ").into()),
        ("CXXFLAGS", cflags.join(" ").into()),
        // A worktree's .git may point outside the mounts; ide-ui's build script takes this.
        ("IRIDIS_COMMIT", commit[..commit.len().min(12)].into()),
    ];
    let env: Vec<(&str, PathBuf)> = env
        .into_iter()
        .chain(XWIN_PINS.iter().map(|&(k, v)| (k, PathBuf::from(v))))
        .collect();
    let mut cmd;
    if o.host {
        if util::probe("cargo-xwin", &["--version"]).is_none() {
            return Err(
                "--host runs cargo xwin on this machine, and cargo-xwin is not on PATH: \
                        drop --host (the Docker image has it), or `cargo install --locked \
                        cargo-xwin@0.25.0`"
                    .into(),
            );
        }
        cmd = util::cargo();
        cmd.current_dir(&root).args(xwin_args());
    } else {
        let image = linux::ensure_image_from(
            CROSS_DOCKERFILE,
            CROSS_IMAGE_NAME,
            o.image.as_deref(),
            "ubuntu:24.04, LLVM 18.1.3 and cargo-xwin 0.25.0",
        )?;
        let uid = util::output(Command::new("id").arg("-u"))?;
        let gid = util::output(Command::new("id").arg("-g"))?;
        cmd = Command::new("docker");
        cmd.args(["run", "--rm", "--user"])
            .arg(format!("{}:{}", uid.trim(), gid.trim()));
        // Same paths inside and out, so cargo's fingerprints and error messages match.
        let mut mounts = BTreeSet::new();
        for p in [
            &cargo_home,
            &rustup_home,
            &xwin_cache,
            &root,
            &target_dir.to_path_buf(),
        ] {
            mounts.insert(p.clone());
        }
        mounts.insert(shaders.to_path_buf());
        for m in &mounts {
            cmd.arg("-v")
                .arg(format!("{}:{}", m.display(), m.display()));
        }
        cmd.arg("-w").arg(&root);
        // The image's own cargo-xwin (/usr/local/bin) before anything in ~/.cargo/bin, so
        // the pinned one runs whatever the host has; `cargo` itself is the host's rustup.
        let path = format!(
            "/usr/local/sbin:/usr/local/bin:{}:/usr/sbin:/usr/bin:/sbin:/bin",
            cargo_home.join("bin").display()
        );
        let mut set = |k: &str, v: &str| {
            cmd.arg("-e").arg(format!("{k}={v}"));
        };
        set("HOME", &home.to_string_lossy());
        set("CARGO_HOME", &cargo_home.to_string_lossy());
        set("RUSTUP_HOME", &rustup_home.to_string_lossy());
        set("PATH", &path);
        set("CARGO_INCREMENTAL", "0");
        set("CARGO_TERM_COLOR", "always");
        // cargo-xwin downloads the MSVC CRT and Windows SDK (about 1.2 GB, once) only after
        // this (ADR 0280 records the licence question).
        set("XWIN_ACCEPT_LICENSE", "1");
        for (k, v) in &env {
            set(k, &v.to_string_lossy());
        }
        cmd.arg(image).arg("cargo").args(xwin_args());
    }
    if o.host {
        cmd.env("CARGO_INCREMENTAL", "0")
            .env("XWIN_ACCEPT_LICENSE", "1");
        for (k, v) in &env {
            cmd.env(k, v);
        }
    }
    println!("running: {cmd:?}");
    util::run(&mut cmd, "cross-build")?;
    let exe = target_dir.join(TARGET).join("release/iridis.exe");
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(format!(
            "the build finished but {} is missing",
            exe.display()
        ))
    }
}

/// LF → CRLF, as a Windows checkout (`core.autocrlf=true`) gave demo.yml's README.md.
fn crlf(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + text.len() / 32);
    for &c in text {
        if c == b'\n' && out.last() != Some(&b'\r') {
            out.push(b'\r');
        }
        out.push(c);
    }
    out
}

/// Iridis' own licence (`LICENSE`, Apache-2.0) and `NOTICE`, shipped at the top of every
/// package (ADR 1432). Embedded when xtask is built, so a package always has the text of
/// the commit it is built from.
pub const LICENCE_FILES: [(&str, &str); 2] = [
    ("LICENSE", include_str!("../../../LICENSE")),
    ("NOTICE", include_str!("../../../NOTICE")),
];

/// The package demo.yml made: `iridis.exe`, `README.md` (docs/demo/README-windows.md) and
/// `sample_project/` (the tracked files of fixtures/library, byte-exact: fixtures are `-text`),
/// plus `THIRD-PARTY-NOTICES.txt` for the exe's dependency graph (F-02, ADR 0281) and
/// Iridis' own `LICENSE` and `NOTICE` (ADR 1432), all CRLF for Notepad.
fn package_entries(exe: &[u8]) -> Res<Vec<(String, Vec<u8>)>> {
    let root = util::root();
    let mut entries = vec![
        ("iridis.exe".to_owned(), exe.to_vec()),
        (
            "README.md".to_owned(),
            crlf(&read(&root.join("docs/demo/README-windows.md"))?),
        ),
        (
            crate::notices::FILE_NAME.to_owned(),
            crlf(crate::notices::generate(TARGET)?.as_bytes()),
        ),
    ];
    for (name, text) in LICENCE_FILES {
        entries.push((name.to_owned(), crlf(text.as_bytes())));
    }
    let listed = util::output(util::git(&root).args(["ls-files", "-z", "--", "fixtures/library"]))?;
    for path in listed.split('\0').filter(|p| !p.is_empty()) {
        let rel = path
            .strip_prefix("fixtures/library/")
            .ok_or_else(|| format!("unexpected path {path}"))?;
        entries.push((format!("sample_project/{rel}"), read(&root.join(path))?));
    }
    Ok(entries)
}

fn windows(o: Opts) -> Res<()> {
    if !o.rest.is_empty() {
        return Err(format!("unexpected arguments: {:?}\n\n{USAGE}", o.rest));
    }
    let root = util::root();
    let commit = util::rev_parse(&root, "HEAD")?;
    let dirty = util::is_dirty(&root);
    if dirty && !o.allow_dirty {
        return Err(
            "the working tree has uncommitted changes: commit them, or pass \
                    --allow-dirty (the zip then matches no commit)"
                .into(),
        );
    }
    check_renderer_source()?;
    let native = cfg!(windows);
    let shaders_dir = absolute(&o.shaders.clone().unwrap_or_else(default_shaders_dir))?;
    let (exe_path, shaders, rule) = if native {
        if o.image.is_some() || o.host || o.from.is_some() {
            return Err(
                "--image, --host and --shaders-from are for the Linux cross-build; on Windows, \
                 gpui compiles the shaders with the Windows SDK's fxc"
                    .into(),
            );
        }
        let tools = msvc::check_prerequisites()?;
        println!("{}", tools.report());
        // Compared with the build's own fxc output; a missing folder is a warning there.
        let shaders = match load_shader_dir(&shaders_dir) {
            Ok(s) => s,
            Err(e) => {
                println!("WARNING committed shaders not usable for the comparison: {e}");
                BTreeMap::new()
            }
        };
        let target_dir = absolute(&o.target_dir.clone().unwrap_or_else(util::target_dir))?;
        let exe = msvc::native_build(&tools, &target_dir, &commit)?;
        (exe, shaders, ShaderRule::Compiled)
    } else {
        if let Some(from) = &o.from {
            extract(from, &shaders_dir)?;
        }
        let shaders = load_shader_dir(&shaders_dir)?;
        println!(
            "shaders: 16 verified .cso files in {}",
            shaders_dir.display()
        );
        ensure_target("rustup".as_ref(), &root)?;
        let target_dir = absolute(
            &o.target_dir
                .clone()
                .unwrap_or_else(|| util::target_dir().join("xwin")),
        )?;
        let exe = cross_build(&o, &target_dir, &shaders_dir, &commit)?;
        (exe, shaders, ShaderRule::Exact)
    };
    let report = check(&exe_path, &shaders, rule, o.reference.as_deref())?;
    println!("{report}");

    let exe = read(&exe_path)?;
    let entries = package_entries(&exe)?;
    let secs: i64 = util::output(util::git(&root).args(["log", "-1", "--format=%ct", "HEAD"]))?
        .trim()
        .parse()
        .map_err(|e| format!("commit time: {e}"))?;
    let archive = zip::build(&entries, secs)?;
    if zip::read(&archive)? != entries {
        return Err("the archive does not read back to its inputs".into());
    }
    let out_dir = absolute(
        &o.out
            .clone()
            .unwrap_or_else(|| util::target_dir().join("demo")),
    )?;
    fs::create_dir_all(&out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let zip_path = out_dir.join(ZIP_NAME);
    fs::write(&zip_path, &archive).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let summary = format!(
        "{ZIP_NAME}\ncommit {commit}{}\nzip {} bytes, sha256 {}\n{} entries\n{report}\n",
        if dirty {
            " (with uncommitted changes)"
        } else {
            ""
        },
        archive.len(),
        sha256_hex(&archive),
        entries.len()
    );
    let side = out_dir.join("Iridis-demo-windows-x86_64.build.txt");
    fs::write(&side, &summary).map_err(|e| format!("{}: {e}", side.display()))?;
    println!(
        "wrote {} ({} bytes, commit {}{})",
        zip_path.display(),
        archive.len(),
        &commit[..12],
        if dirty { ", dirty" } else { "" }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_converts_once() {
        assert_eq!(crlf(b"a\nb\r\nc\n"), b"a\r\nb\r\nc\r\n");
        assert_eq!(crlf(b""), b"");
    }

    #[test]
    fn shader_dir_round_trip_and_exe_check() {
        let dir = util::target_dir().join("xtask-test-demo-shaders");
        let _ = fs::remove_dir_all(&dir);
        let exe_path = dir.join("fake.exe");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&exe_path, dxbc::tests::fake_exe()).unwrap();
        extract(&exe_path, &dir).unwrap();
        let files = load_shader_dir(&dir).unwrap();
        assert_eq!(files.len(), 16);
        // A file holding the wrong shader is caught.
        fs::copy(dir.join("quad_ps.cso"), dir.join("shadow_ps.cso")).unwrap();
        let e = load_shader_dir(&dir).err().unwrap();
        assert!(e.contains("shadow_ps.cso"), "{e}");
        // The fake exe is not a PE.
        assert!(check(&exe_path, &files, ShaderRule::Exact, None).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_packaged_licence_is_the_repositorys() {
        for (name, text) in LICENCE_FILES {
            let file = fs::read_to_string(util::root().join(name)).unwrap();
            assert_eq!(file, text, "{name}");
        }
        assert!(LICENCE_FILES[0].1.contains("Version 2.0, January 2004"));
        assert!(LICENCE_FILES[1].1.contains("Apache License, Version 2.0"));
    }

    #[test]
    fn crlf_leaves_a_windows_checkout_alone() {
        // core.autocrlf=true already gave the README CRLF: converting again changes nothing.
        let once = crlf(b"# Iridis\n\nRun it.\n");
        assert_eq!(crlf(&once), once);
    }

    #[test]
    fn the_committed_shaders_are_found_and_verified() {
        let dir = default_shaders_dir();
        assert!(
            dir.starts_with(util::root().join(SHADER_ASSETS)),
            "{}",
            dir.display()
        );
        let files = load_shader_dir(&dir).unwrap();
        assert_eq!(files.len(), 16);
        let sums = fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
        verify_sums(&sums, &files).unwrap();
        // The known-good hash of the first file (docs/demo/build-windows-locally.md).
        assert_eq!(
            sha256_hex(&files["monochrome_sprite_ps.cso"]),
            "4e167bf4b29b43f14313ff68bc1235591f3adc9f86715c44d88675ba78e15d75"
        );
        assert!(dir.join("README.md").is_file());
    }

    #[test]
    fn checksums_catch_a_changed_missing_or_extra_file_and_accept_crlf() {
        let files: BTreeMap<String, Vec<u8>> = [("a.cso", b"A".to_vec()), ("b.cso", b"B".to_vec())]
            .into_iter()
            .map(|(n, d)| (n.to_owned(), d))
            .collect();
        let good = format!(
            "# comment\r\n{}  a.cso\r\n{}  b.cso\r\n",
            sha256_hex(b"A"),
            sha256_hex(b"B")
        );
        verify_sums(&good, &files).unwrap();
        let changed = good.replace(&sha256_hex(b"B"), &sha256_hex(b"B\r"));
        assert!(
            verify_sums(&changed, &files)
                .unwrap_err()
                .contains("b.cso (hash differs)")
        );
        let missing = format!("{}  a.cso\n", sha256_hex(b"A"));
        assert!(
            verify_sums(&missing, &files)
                .unwrap_err()
                .contains("b.cso (not listed)")
        );
        let extra = format!("{good}{}  c.cso\n", sha256_hex(b"C"));
        assert!(
            verify_sums(&extra, &files)
                .unwrap_err()
                .contains("c.cso (listed")
        );
        assert!(verify_sums("garbage\n", &files).is_err());
    }

    #[test]
    fn a_renderer_pin_change_says_what_to_do() {
        let here = format!("{} v{}", dxbc::RENDERER, dxbc::RENDERER_VERSION);
        check_renderer_line(&here).unwrap();
        check_renderer_line(&format!("{here}\n")).unwrap();
        let e = check_renderer_line("gpui_renderer_d3d11 v0.4.0").unwrap_err();
        for step in [
            "gpui_renderer_d3d11 v0.4.0",
            "RENDERER_VERSION",
            "SHADERS_HLSL_SHA256",
            "xtask/src/demo/dxbc.rs",
            "cargo xtask demo windows --allow-dirty",
            "cargo xtask demo shaders --from",
            SHADER_ASSETS,
            "When the gpui pin moves",
        ] {
            assert!(e.contains(step), "missing {step:?} in:\n{e}");
        }
        assert!(
            check_renderer_line("")
                .unwrap_err()
                .contains("no gpui_renderer_d3d11")
        );
        check_hlsl_hash(Path::new("s.hlsl"), dxbc::SHADERS_HLSL_SHA256).unwrap();
        let e = check_hlsl_hash(Path::new("s.hlsl"), "00").unwrap_err();
        assert!(
            e.contains("SHA-256 00") && e.contains("cargo xtask demo shaders"),
            "{e}"
        );
    }

    #[test]
    fn the_cross_build_image_is_tagged_by_its_dockerfile() {
        let text = fs::read(util::root().join(CROSS_DOCKERFILE)).unwrap();
        let tag = linux::image_tag(CROSS_IMAGE_NAME, &text);
        assert_eq!(
            tag,
            format!("iridis-windows-cross:{}", &sha256_hex(&text)[..12])
        );
        let mut edited = text.clone();
        edited.extend_from_slice(b"\n# edit\n");
        assert_ne!(linux::image_tag(CROSS_IMAGE_NAME, &edited), tag);
        let df = String::from_utf8(text).unwrap();
        // The recipe of iridis-xwin:spike, plus the pinned, checksummed cargo-xwin.
        for want in [
            "FROM ubuntu:24.04",
            "clang-18=$LLVM lld-18=$LLVM llvm-18=$LLVM",
            "/usr/local/bin/clang-cl",
            "/usr/local/bin/lld-link",
            "llvm-lib llvm-rc",
            "cargo-xwin/releases/download/v0.25.0/",
            "sha256sum -c",
        ] {
            assert!(df.contains(want), "{want}");
        }
    }

    #[test]
    fn the_cross_build_image_pins_its_base_and_compiler() {
        let df = fs::read_to_string(util::root().join(CROSS_DOCKERFILE)).unwrap();
        // The base by digest (an index: amd64 and arm64), LLVM by version.
        assert!(
            df.contains("FROM ubuntu:24.04@sha256:"),
            "base not pinned by digest"
        );
        assert!(df.contains("ARG LLVM=1:18.1.3-1ubuntu1"), "LLVM not pinned");
        for pkg in [
            "clang-18",
            "lld-18",
            "llvm-18",
            "libllvm18",
            "libclang-cpp18",
        ] {
            assert!(df.contains(&format!("{pkg}=$LLVM")), "{pkg} not pinned");
        }
        // An arm64 machine gets a clear message, not an x86_64 binary that won't start.
        assert!(df.contains(r#"[ "$(uname -m)" = x86_64 ] ||"#));
    }

    /// A cargo-xwin 0.25.0 `xwin/DONE`: the architectures, then the packages it unpacked.
    const DONE: &str = "x86_64 aarch64\nMicrosoft.VC.14.44.17.14.CRT.Headers.base.vsix\n\
        Microsoft.VC.14.44.17.14.CRT.x64.Desktop.base.vsix\n\
        Win11SDK_10.0.26100_headers.msi\nWin11SDK_10.0.26100_libs_x86_64.msi\nucrt.msi\n";

    #[test]
    fn a_cargo_xwin_cache_of_other_versions_is_refused() {
        let (crt, sdk) = xwin_cache_versions(DONE);
        assert_eq!(crt.into_iter().collect::<Vec<_>>(), ["14.44.17.14"]);
        assert_eq!(sdk.into_iter().collect::<Vec<_>>(), ["10.0.26100"]);
        let cache = Path::new("/home/user/.cache/cargo-xwin");
        // The published zip's cache, or none (cargo-xwin then downloads the pins).
        assert_eq!(check_xwin_cache(Some(DONE), cache), Ok(()));
        assert_eq!(check_xwin_cache(None, cache), Ok(()));
        // A newer CRT, an older SDK, or a DONE that names no packages.
        let newer = DONE.replace("14.44.17.14", "14.50.18.0");
        let e = check_xwin_cache(Some(&newer), cache).unwrap_err();
        assert!(
            e.contains("MSVC CRT 14.50.18.0") && e.contains("XWIN_CACHE_DIR"),
            "{e}"
        );
        let older = DONE.replace("Win11SDK_10.0.26100", "Win10SDK_10.0.22621");
        let e = check_xwin_cache(Some(&older), cache).unwrap_err();
        assert!(e.contains("Windows SDK 10.0.22621"), "{e}");
        let e = check_xwin_cache(Some("x86_64 aarch64"), cache).unwrap_err();
        assert!(e.contains("CRT none named"), "{e}");
        // The pins reach the build: the three cargo-xwin variables.
        let keys: Vec<_> = XWIN_PINS.iter().map(|p| p.0).collect();
        assert_eq!(
            keys,
            ["XWIN_VERSION", "XWIN_CRT_VERSION", "XWIN_SDK_VERSION"]
        );
    }

    #[test]
    fn the_docker_cross_build_refuses_hosts_it_cannot_run_on() {
        assert_eq!(check_cross_host("linux", "x86_64", false), Ok(()));
        let e = check_cross_host("linux", "aarch64", false).unwrap_err();
        assert!(e.contains("aarch64") && e.contains("--host"), "{e}");
        // Someone's own image may carry an arm64 cargo-xwin.
        assert_eq!(check_cross_host("linux", "aarch64", true), Ok(()));
        // A Mac's toolchain can't run in a Linux container, whatever the image.
        let e = check_cross_host("macos", "aarch64", true).unwrap_err();
        assert!(
            e.contains("not macos") && e.contains("README-windows.md"),
            "{e}"
        );
    }

    #[test]
    fn home_is_the_user_profile_on_windows() {
        let env = |k: &str| match k {
            "USERPROFILE" => Some(r"C:\Users\First Last".into()),
            "HOME" => Some("/c/Users/First Last".into()),
            _ => None,
        };
        assert_eq!(
            home_from(env, true).unwrap(),
            PathBuf::from(r"C:\Users\First Last")
        );
        assert_eq!(
            home_from(env, false).unwrap(),
            PathBuf::from("/c/Users/First Last")
        );
        assert!(
            home_from(|_| None, true)
                .unwrap_err()
                .contains("USERPROFILE")
        );
    }

    #[test]
    fn remap_flags_keep_a_path_with_spaces_whole() {
        let maps = linux::remaps(
            Path::new(r"C:\Users\First Last"),
            Path::new(r"C:\Users\First Last\.cargo"),
            Path::new(r"C:\Users\First Last\.rustup"),
            Path::new(r"C:\Users\First Last\src\iridis"),
            Path::new(r"C:\Users\First Last\src\iridis\target"),
        );
        let flags = remap_rustflags(&maps);
        let args: Vec<&str> = flags.split('\x1f').collect();
        assert_eq!(args.len(), 5);
        assert_eq!(
            args[0],
            r"--remap-path-prefix=C:\Users\First Last=/home/builder"
        );
        assert_eq!(
            args[4],
            r"--remap-path-prefix=C:\Users\First Last\src\iridis\target=/target"
        );
    }

    /// A fake `rustup`: `target list --installed` prints `$FAKE_LIST`; `target add` logs.
    #[cfg(unix)]
    fn fake_rustup(dir: &Path, installed: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("rustup");
        let log = dir.join("log");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"$@\" >> '{}'\nif [ \"$2\" = list ]; then printf '{}'; fi\n",
                log.display(),
                installed
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    /// `ensure_target` with a script this process has just written. While another test
    /// thread forks, its child holds the script's write handle until it execs, and exec
    /// of the script then fails with "Text file busy" (ETXTBSY): wait and try again.
    #[cfg(unix)]
    fn ensure_target_retrying(rustup: &Path, root: &Path) -> Res<bool> {
        let mut tries = 0;
        loop {
            match ensure_target(rustup.as_os_str(), root) {
                Err(e) if e.contains("Text file busy") && tries < 50 => {
                    tries += 1;
                    // A `list` that ran before a busy `add` must not count twice.
                    let _ = fs::remove_file(rustup.with_file_name("log"));
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                r => return r,
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_windows_target_is_added_and_a_present_one_left() {
        // One folder per process: two `cargo test` runs on one target folder never share it.
        let dir = util::target_dir().join(format!("xtask-test-fake-rustup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let root = util::root();
        let rustup = fake_rustup(&dir, "x86_64-unknown-linux-gnu\\n");
        assert!(ensure_target_retrying(&rustup, &root).unwrap());
        let log = fs::read_to_string(dir.join("log")).unwrap();
        assert_eq!(
            log,
            format!("target list --installed\ntarget add {TARGET}\n")
        );
        fs::remove_file(dir.join("log")).unwrap();
        let rustup = fake_rustup(&dir, &format!("x86_64-unknown-linux-gnu\\n{TARGET}\\n"));
        assert!(!ensure_target_retrying(&rustup, &root).unwrap());
        let log = fs::read_to_string(dir.join("log")).unwrap();
        assert_eq!(log, "target list --installed\n", "no add when present");
        // No rustup at all: the error says what is needed.
        let e = ensure_target(dir.join("none").as_os_str(), &root).unwrap_err();
        assert!(e.contains("rustup is needed"), "{e}");
        let _ = fs::remove_dir_all(&dir);
    }
}
