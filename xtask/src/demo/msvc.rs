//! `cargo xtask demo windows` on Windows (ADR 1234): a native MSVC release build, in which
//! gpui's build script compiles the D3D11 shaders with the Windows SDK's `fxc.exe`.
//!
//! Before building, it checks what the build needs and names what is missing: rustup with
//! the `x86_64-pc-windows-msvc` standard library (added when missing), the MSVC compiler and
//! linker, and `fxc.exe` from the Windows SDK. Visual Studio Build Tools with the "Desktop
//! development with C++" workload provides the last two. The lookups mirror what cc and
//! gpui's build script do: `cl.exe`/`link.exe` on `PATH` (a Developer prompt) or the newest
//! Visual Studio with the x64 C++ tools (`vswhere.exe`, Preview included), and `KitsRoot10`
//! from the registry (`reg query`) or the default `Windows Kits\10` folder. The Rust host
//! must be MSVC (ADR 1238): a GNU one is refused, and an ARM64 one also needs the ARM64 C++
//! tools for its build scripts.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{TARGET, linux};
use crate::util::{self, Res};

/// The Visual Studio component with the x64 MSVC compiler and linker.
const VC_COMPONENT: &str = "Microsoft.VisualStudio.Component.VC.Tools.x86.x64";
/// The Visual Studio component with the ARM64 MSVC compiler and linker: an ARM64 Rust
/// toolchain builds the build scripts for ARM64.
const VC_ARM64_COMPONENT: &str = "Microsoft.VisualStudio.Component.VC.Tools.ARM64";

/// The fix for missing C++ build tools or Windows SDK.
pub const BUILD_TOOLS_HELP: &str = "Install Visual Studio Build Tools 2022 (free) with the \
\"Desktop development with C++\" workload, which includes MSVC and the Windows SDK:
  winget install --id Microsoft.VisualStudio.2022.BuildTools --override \"--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended\"
or download it from https://visualstudio.microsoft.com/downloads/ (Tools for Visual Studio), \
tick \"Desktop development with C++\" and install. Then open a new terminal and run this \
command again.";

/// Where the MSVC tools were found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msvc {
    /// `cl.exe` and `link.exe` on `PATH` (a Developer Command Prompt or PowerShell).
    OnPath(PathBuf),
    /// A Visual Studio installation with the x64 C++ tools; this is its `link.exe`.
    Installed(PathBuf),
}

/// What the native build uses.
#[derive(Debug, Clone)]
pub struct Tools {
    /// The MSVC tools.
    pub msvc: Msvc,
    /// `fxc.exe`, passed to gpui's build script as `GPUI_FXC_PATH`.
    pub fxc: PathBuf,
    /// Whether `rustup target add` ran.
    pub added_target: bool,
}

impl Tools {
    /// One line per tool, for the build log.
    pub fn report(&self) -> String {
        let msvc = match &self.msvc {
            Msvc::OnPath(p) => format!("MSVC: cl.exe and link.exe on PATH ({})", p.display()),
            Msvc::Installed(p) => format!("MSVC: {}", p.display()),
        };
        format!(
            "rust: {TARGET} standard library {}\n{msvc}\nWindows SDK: {}",
            if self.added_target {
                "added"
            } else {
                "installed"
            },
            self.fxc.display()
        )
    }
}

/// `name` in one of the `PATH` directories, if any.
pub fn find_on_path(path: Option<&OsStr>, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// The first non-empty line `vswhere.exe -property installationPath` printed.
pub fn parse_vswhere(out: &str) -> Option<PathBuf> {
    out.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(PathBuf::from)
}

/// Version-like folder names (`14.44.35207`, `10.0.26100.0`) compared by their numbers.
fn version_key(name: &str) -> Option<Vec<u64>> {
    name.split('.').map(|p| p.parse().ok()).collect()
}

/// The subfolders of `dir` whose names are versions, newest first.
fn versions_newest_first(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<(Vec<u64>, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let key = version_key(&e.file_name().to_string_lossy())?;
            Some((key, e.path()))
        })
        .collect();
    v.sort();
    v.into_iter().rev().map(|(_, p)| p).collect()
}

/// The `link.exe` of a Visual Studio installation that targets `arch` (`x64`, `arm64`):
/// the newest `VC\Tools\MSVC\<version>\bin\Host<x64|ARM64|x86>\<arch>\link.exe` (an
/// ARM64 PC runs x64 and x86 tools too).
pub fn find_msvc_link(install: &Path, arch: &str) -> Option<PathBuf> {
    let tools = install.join("VC").join("Tools").join("MSVC");
    versions_newest_first(&tools).into_iter().find_map(|v| {
        ["Hostx64", "HostARM64", "Hostx86"]
            .iter()
            .map(|h| v.join("bin").join(h).join(arch).join("link.exe"))
            .find(|p| p.is_file())
    })
}

/// The host triple in `rustc -vV` output (`host: x86_64-pc-windows-msvc`).
pub fn parse_rustc_host(out: &str) -> Option<&str> {
    out.lines()
        .find_map(|l| l.strip_prefix("host:"))
        .map(str::trim)
        .filter(|h| !h.is_empty())
}

/// What the Rust host toolchain `host` means for the build: whether its build scripts are
/// ARM64 (they then need the ARM64 C++ tools too), or why it can't build the exe.
pub fn rust_host(host: &str) -> Result<bool, String> {
    match host {
        "x86_64-pc-windows-msvc" => Ok(false),
        "aarch64-pc-windows-msvc" => Ok(true),
        h if h.contains("-windows-gnu") => Err(format!(
            "the Rust toolchain is {h}, a GNU (MinGW) one: its build scripts need MinGW, \
             while the exe is built with MSVC. Switch to MSVC with `rustup set default-host \
             x86_64-pc-windows-msvc` (rustup then installs the pinned Rust for it on the next \
             run)"
        )),
        h => Err(format!(
            "the Rust toolchain is {h}: the Windows build needs x86_64-pc-windows-msvc \
             (`rustup set default-host x86_64-pc-windows-msvc`)"
        )),
    }
}

/// `vswhere.exe` arguments: the newest installation, Preview ones included, with the
/// component `requires` (or with anything, if `None`).
pub fn vswhere_args(requires: Option<&str>) -> Vec<&str> {
    let mut a = vec!["-latest", "-prerelease", "-products", "*"];
    if let Some(r) = requires {
        a.extend(["-requires", r]);
    }
    a.extend(["-property", "installationPath", "-utf8"]);
    a
}

/// A missing piece, and whether installing Build Tools ([`BUILD_TOOLS_HELP`]) fixes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// What is missing, with its own fix when Build Tools isn't it.
    pub text: String,
    /// Whether [`BUILD_TOOLS_HELP`] applies.
    pub build_tools: bool,
}

impl Problem {
    fn rust(text: String) -> Self {
        Problem {
            text,
            build_tools: false,
        }
    }

    fn tools(text: String) -> Self {
        Problem {
            text,
            build_tools: true,
        }
    }
}

/// What `vswhere.exe` found: the newest installation with the x64 C++ tools, and the
/// newest installation of any kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VsFound {
    /// With [`VC_COMPONENT`].
    pub with_tools: Option<PathBuf>,
    /// Any product (Visual Studio, Build Tools, Preview).
    pub any: Option<PathBuf>,
}

/// The MSVC tools from what was found: `cl.exe` and `link.exe` on `PATH` (their folder),
/// `vs` (vswhere's answer, `Err` if vswhere.exe is missing), and `link` (the linker of an
/// installation for a target arch, [`find_msvc_link`]). An ARM64 Rust toolchain also needs
/// the installation's ARM64 linker, whatever `PATH` holds: cc and rustc find the build
/// scripts' tools through the Visual Studio setup API.
pub fn choose_msvc(
    on_path: Option<PathBuf>,
    vs: Result<VsFound, String>,
    arm64_host: bool,
    link: impl Fn(&Path, &str) -> Option<PathBuf>,
) -> Result<Msvc, Problem> {
    if let (Some(dir), false) = (&on_path, arm64_host) {
        return Ok(Msvc::OnPath(dir.clone()));
    }
    let vs = vs.map_err(Problem::tools)?;
    let Some(install) = vs.with_tools else {
        return Err(Problem::tools(match vs.any {
            Some(p) => format!(
                "{} is installed without the C++ build tools (\"Desktop development with \
                 C++\"): add them in the Visual Studio Installer (Modify)",
                p.display()
            ),
            None => {
                "no Visual Studio or Build Tools installation found (vswhere lists none)".to_owned()
            }
        }));
    };
    let x64 = link(&install, "x64").ok_or_else(|| {
        Problem::tools(format!(
            "{} has no x64 link.exe under VC\\Tools\\MSVC: add \"Desktop development with \
             C++\" in the Visual Studio Installer",
            install.display()
        ))
    })?;
    if arm64_host && link(&install, "arm64").is_none() {
        return Err(Problem::rust(format!(
            "the Rust toolchain is aarch64-pc-windows-msvc (an ARM64 PC), so the build scripts \
             are built for ARM64 and need the ARM64 C++ tools, which {} lacks. In the Visual \
             Studio Installer, Modify, Individual components, tick \"MSVC v143 - VS 2022 C++ \
             ARM64/ARM64EC build tools (Latest)\" ({VC_ARM64_COMPONENT}). Or build with the \
             x64 toolchain: `rustup set default-host x86_64-pc-windows-msvc`",
            install.display()
        )));
    }
    Ok(match on_path {
        Some(dir) => Msvc::OnPath(dir),
        None => Msvc::Installed(x64),
    })
}

/// The result of the checks: the tools, or one error naming each problem, followed by
/// [`BUILD_TOOLS_HELP`] only when installing Build Tools fixes one of them.
pub fn verdict(
    mut problems: Vec<Problem>,
    msvc: Result<Msvc, Problem>,
    fxc: Result<PathBuf, String>,
    added_target: bool,
) -> Res<Tools> {
    let msvc = msvc.map_err(|p| problems.push(p)).ok();
    let fxc = fxc.map_err(|e| problems.push(Problem::tools(e))).ok();
    match (msvc, fxc) {
        (Some(msvc), Some(fxc)) if problems.is_empty() => Ok(Tools {
            msvc,
            fxc,
            added_target,
        }),
        _ => {
            let help = if problems.iter().any(|p| p.build_tools) {
                format!("\n\n{BUILD_TOOLS_HELP}")
            } else {
                String::new()
            };
            let list: Vec<&str> = problems.iter().map(|p| p.text.as_str()).collect();
            Err(format!(
                "the Windows build cannot start:\n  {}{help}",
                list.join("\n  ")
            ))
        }
    }
}

/// The value of `name` in `reg query … /v name` output
/// (`    KitsRoot10    REG_SZ    C:\Program Files (x86)\Windows Kits\10\`).
pub fn parse_reg_sz(out: &str, name: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let rest = l.trim_start().strip_prefix(name)?;
        let rest = rest.trim_start().strip_prefix("REG_SZ")?;
        let v = rest.trim();
        (!v.is_empty()).then(|| v.to_owned())
    })
}

/// `fxc.exe` in a Windows Kits root: the newest `bin\<10.x>\x64\fxc.exe`, else the older
/// `bin\x64\fxc.exe` layout.
pub fn find_fxc(kits_root: &Path) -> Option<PathBuf> {
    let bin = kits_root.join("bin");
    versions_newest_first(&bin)
        .into_iter()
        .map(|v| v.join("x64").join("fxc.exe"))
        .chain([bin.join("x64").join("fxc.exe")])
        .find(|p| p.is_file())
}

/// Where Windows Kits 10 may be: the registry's `KitsRoot10` (64- and 32-bit views), then
/// `%ProgramFiles(x86)%\Windows Kits\10`.
fn kits_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for key in [
        r"HKLM\SOFTWARE\Microsoft\Windows Kits\Installed Roots",
        r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows Kits\Installed Roots",
    ] {
        let out = Command::new("reg")
            .args(["query", key, "/v", "KitsRoot10"])
            .output();
        if let Ok(o) = out
            && o.status.success()
            && let Some(v) = parse_reg_sz(&String::from_utf8_lossy(&o.stdout), "KitsRoot10")
        {
            roots.push(PathBuf::from(v));
        }
    }
    if let Some(pf) = std::env::var_os("ProgramFiles(x86)") {
        roots.push(PathBuf::from(pf).join("Windows Kits").join("10"));
    }
    roots
}

/// The MSVC tools: a Developer prompt's `PATH`, else `vswhere.exe` ([`choose_msvc`]).
fn find_msvc(arm64_host: bool) -> Result<Msvc, Problem> {
    let path = std::env::var_os("PATH");
    let on_path = match (
        find_on_path(path.as_deref(), "cl.exe"),
        find_on_path(path.as_deref(), "link.exe"),
    ) {
        (Some(cl), Some(_)) => Some(cl.parent().unwrap_or(&cl).to_path_buf()),
        _ => None,
    };
    let vswhere = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    let vs = if on_path.is_some() && !arm64_host {
        Ok(VsFound::default()) // not needed
    } else if !vswhere.is_file() {
        Err(format!(
            "no Visual Studio or Build Tools found ({} is missing, and cl.exe is not on PATH)",
            vswhere.display()
        ))
    } else {
        let query = |requires| {
            util::output(Command::new(&vswhere).args(vswhere_args(requires)))
                .map(|out| parse_vswhere(&out))
        };
        query(Some(VC_COMPONENT)).and_then(|with_tools| {
            Ok(VsFound {
                any: if with_tools.is_some() {
                    None
                } else {
                    query(None)?
                },
                with_tools,
            })
        })
    };
    choose_msvc(on_path, vs, arm64_host, find_msvc_link)
}

/// `fxc.exe`: `GPUI_FXC_PATH` if set, else the Windows SDK's.
fn find_sdk_fxc() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("GPUI_FXC_PATH").filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_file() {
            Ok(p)
        } else {
            Err(format!(
                "GPUI_FXC_PATH is {}, which is not a file",
                p.display()
            ))
        };
    }
    let roots = kits_roots();
    roots.iter().find_map(|r| find_fxc(r)).ok_or_else(|| {
        format!(
            "no Windows 10/11 SDK with fxc.exe found (looked in {})",
            roots
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

/// The Rust host triple of the pinned toolchain (`rustc -vV` in the repository).
fn rustc_host(root: &Path) -> Result<String, String> {
    let out = util::output(Command::new("rustc").current_dir(root).arg("-vV")).map_err(|e| {
        format!(
            "{e}\nrustup is needed to build the Windows demo (https://rustup.rs); the \
             toolchain comes from rust-toolchain.toml"
        )
    })?;
    parse_rustc_host(&out)
        .map(str::to_owned)
        .ok_or_else(|| format!("`rustc -vV` printed no host line:\n{out}"))
}

/// Everything the native build needs, or one error naming each missing piece and the fix.
pub fn check_prerequisites() -> Res<Tools> {
    let root = util::root();
    let mut problems = Vec::new();
    // The host first: a GNU toolchain would otherwise get the MSVC target added for nothing.
    let arm64_host = match rustc_host(&root).and_then(|h| rust_host(&h)) {
        Ok(a) => a,
        Err(e) => {
            problems.push(Problem::rust(e));
            false
        }
    };
    let mut added_target = false;
    if problems.is_empty() {
        match super::ensure_target(OsStr::new("rustup"), &root) {
            Ok(a) => added_target = a,
            Err(e) => problems.push(Problem::rust(e)),
        }
    }
    verdict(
        problems,
        find_msvc(arm64_host),
        find_sdk_fxc(),
        added_target,
    )
}

/// The exe path of a native build into `target_dir`.
pub fn exe_path(target_dir: &Path) -> PathBuf {
    target_dir.join(TARGET).join("release").join("iridis.exe")
}

/// `cargo build --release --locked --target x86_64-pc-windows-msvc -p ide-ui`, with the
/// build machine's paths remapped (ADR 1211) and gpui's shaders compiled by `tools.fxc`.
pub fn native_build(tools: &Tools, target_dir: &Path, commit: &str) -> Res<PathBuf> {
    let root = util::root();
    let home = super::home()?;
    let cargo_home = super::env_dir("CARGO_HOME", || Ok(home.join(".cargo")))?;
    let rustup_home = super::env_dir("RUSTUP_HOME", || Ok(home.join(".rustup")))?;
    fs::create_dir_all(target_dir).map_err(|e| format!("{}: {e}", target_dir.display()))?;
    let maps = linux::remaps(&home, &cargo_home, &rustup_home, &root, target_dir);
    let mut cmd = util::cargo();
    cmd.current_dir(&root)
        .args(["build", "--release", "--locked", "--target", TARGET])
        .args(["-p", "ide-ui"])
        .env("CARGO_TARGET_DIR", target_dir)
        .env("CARGO_ENCODED_RUSTFLAGS", super::remap_rustflags(&maps))
        .env("CARGO_INCREMENTAL", "0")
        .env("IRIDIS_COMMIT", &commit[..commit.len().min(12)])
        .env("GPUI_FXC_PATH", &tools.fxc)
        // Precompiled shaders are the cross-build's; here fxc compiles them.
        .env_remove("GPUI_SHADERS_DIR");
    println!("running: {cmd:?}");
    util::run(&mut cmd, "Windows build")?;
    let exe = exe_path(target_dir);
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(format!(
            "the build finished but {} is missing",
            exe.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = util::target_dir().join(format!("xtask-test-msvc-{name}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"").unwrap();
    }

    #[test]
    fn reg_query_output_gives_the_kits_root_with_spaces() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows Kits\\Installed Roots\r\n    \
                   KitsRoot10    REG_SZ    C:\\Program Files (x86)\\Windows Kits\\10\\\r\n\r\n";
        assert_eq!(
            parse_reg_sz(out, "KitsRoot10").as_deref(),
            Some("C:\\Program Files (x86)\\Windows Kits\\10\\")
        );
        assert_eq!(parse_reg_sz(out, "KitsRoot81"), None);
        assert_eq!(
            parse_reg_sz("    KitsRoot10    REG_SZ    \r\n", "KitsRoot10"),
            None
        );
    }

    #[test]
    fn vswhere_output_gives_the_first_installation() {
        assert_eq!(
            parse_vswhere(
                "\r\nC:\\Program Files (x86)\\Microsoft Visual Studio\\2022\\BuildTools\r\n"
            ),
            Some(PathBuf::from(
                "C:\\Program Files (x86)\\Microsoft Visual Studio\\2022\\BuildTools"
            ))
        );
        // No installation with the C++ component: vswhere prints nothing.
        assert_eq!(parse_vswhere("\r\n"), None);
    }

    #[test]
    fn the_newest_sdk_with_fxc_wins_and_a_bare_kit_has_none() {
        let root = scratch("kits");
        assert_eq!(find_fxc(&root), None);
        // An SDK folder without x64 fxc (an ARM-only or partial install) is skipped.
        fs::create_dir_all(root.join("bin/10.0.26100.0/arm64")).unwrap();
        touch(&root.join("bin/10.0.19041.0/x64/fxc.exe"));
        touch(&root.join("bin/10.0.22621.0/x64/fxc.exe"));
        touch(&root.join("bin/10.0.9999.0/x64/fxc.exe"));
        assert_eq!(
            find_fxc(&root),
            Some(root.join("bin/10.0.22621.0/x64/fxc.exe")),
            "numeric, not text, order"
        );
        let old = scratch("kits-old");
        touch(&old.join("bin/x64/fxc.exe"));
        assert_eq!(find_fxc(&old), Some(old.join("bin/x64/fxc.exe")));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&old);
    }

    #[test]
    fn the_newest_msvc_with_an_x64_linker_is_found() {
        let vs = scratch("vs");
        assert_eq!(find_msvc_link(&vs, "x64"), None);
        touch(&vs.join("VC/Tools/MSVC/14.38.33130/bin/Hostx64/x64/link.exe"));
        // Newer, but only the x86 linker: skipped.
        touch(&vs.join("VC/Tools/MSVC/14.44.35207/bin/Hostx64/x86/link.exe"));
        assert_eq!(
            find_msvc_link(&vs, "x64"),
            Some(vs.join("VC/Tools/MSVC/14.38.33130/bin/Hostx64/x64/link.exe"))
        );
        // An ARM64 PC's host tools that target x64 count.
        touch(&vs.join("VC/Tools/MSVC/14.50.1/bin/HostARM64/x64/link.exe"));
        assert_eq!(
            find_msvc_link(&vs, "x64"),
            Some(vs.join("VC/Tools/MSVC/14.50.1/bin/HostARM64/x64/link.exe"))
        );
        let _ = fs::remove_dir_all(&vs);
    }

    /// A fake [`find_msvc_link`]: the linkers `arches` of any installation.
    fn links(arches: &'static [&'static str]) -> impl Fn(&Path, &str) -> Option<PathBuf> {
        move |install, arch| {
            arches
                .contains(&arch)
                .then(|| install.join(arch).join("link.exe"))
        }
    }

    #[test]
    fn vswhere_counts_preview_installations() {
        // On main the query had no -prerelease: a Preview-only machine was told it had no
        // C++ tools.
        let a = vswhere_args(Some(VC_COMPONENT));
        assert!(a.contains(&"-prerelease"), "{a:?}");
        assert_eq!(
            a[a.iter().position(|x| *x == "-requires").unwrap() + 1],
            VC_COMPONENT
        );
        assert!(!vswhere_args(None).contains(&"-requires"));
    }

    #[test]
    fn no_visual_studio_and_one_without_cpp_are_told_apart() {
        let preview = PathBuf::from(r"C:\Program Files\Microsoft Visual Studio\2022\Preview");
        let found = |with_tools: bool| VsFound {
            with_tools: with_tools.then(|| preview.clone()),
            any: Some(preview.clone()),
        };
        assert_eq!(
            choose_msvc(None, Ok(found(true)), false, links(&["x64"])),
            Ok(Msvc::Installed(preview.join("x64").join("link.exe")))
        );
        let e = choose_msvc(None, Ok(found(false)), false, links(&["x64"])).unwrap_err();
        assert!(
            e.text.contains("Preview is installed without the C++"),
            "{e:?}"
        );
        assert!(e.build_tools);
        let e = choose_msvc(None, Ok(VsFound::default()), false, links(&[])).unwrap_err();
        assert!(
            e.text
                .contains("no Visual Studio or Build Tools installation"),
            "{e:?}"
        );
        let e = choose_msvc(None, Ok(found(true)), false, links(&[])).unwrap_err();
        assert!(e.text.contains("no x64 link.exe"), "{e:?}");
        // A Developer prompt needs no vswhere.
        let dev = PathBuf::from(r"C:\VS\bin\Hostx64\x64");
        assert_eq!(
            choose_msvc(
                Some(dev.clone()),
                Err("no vswhere".into()),
                false,
                links(&[])
            ),
            Ok(Msvc::OnPath(dev))
        );
    }

    #[test]
    fn the_rust_host_must_be_msvc_and_an_arm64_one_needs_the_arm64_tools() {
        let vv = "rustc 1.100.1 (abc 2026-12-01)\nbinary: rustc\nhost: x86_64-pc-windows-gnu\n";
        assert_eq!(parse_rustc_host(vv), Some("x86_64-pc-windows-gnu"));
        assert_eq!(parse_rustc_host("rustc 1.100.1\n"), None);
        // On main a GNU host passed the checks and failed in the build.
        let e = rust_host("x86_64-pc-windows-gnu").unwrap_err();
        assert!(e.contains("GNU (MinGW)"), "{e}");
        assert!(
            e.contains("rustup set default-host x86_64-pc-windows-msvc"),
            "{e}"
        );
        assert!(rust_host("x86_64-pc-windows-gnullvm").is_err());
        assert!(rust_host("i686-pc-windows-msvc").is_err());
        assert_eq!(rust_host("x86_64-pc-windows-msvc"), Ok(false));
        assert_eq!(rust_host("aarch64-pc-windows-msvc"), Ok(true));
        // ARM64: the x64 linker alone is not enough (on main it was), even on a Developer
        // prompt's PATH.
        let vs = Ok(VsFound {
            with_tools: Some(PathBuf::from(r"C:\BuildTools")),
            any: None,
        });
        let dev = PathBuf::from(r"C:\BuildTools\bin\HostARM64\x64");
        for on_path in [None, Some(dev.clone())] {
            let e = choose_msvc(on_path, vs.clone(), true, links(&["x64"])).unwrap_err();
            assert!(e.text.contains(VC_ARM64_COMPONENT), "{e:?}");
            assert!(!e.build_tools, "its own fix");
        }
        assert_eq!(
            choose_msvc(Some(dev.clone()), vs, true, links(&["x64", "arm64"])),
            Ok(Msvc::OnPath(dev))
        );
        // The real lookup: an ARM64-targeting linker under any host folder.
        let d = scratch("arm64");
        touch(&d.join("VC/Tools/MSVC/14.44.35207/bin/HostARM64/arm64/link.exe"));
        assert_eq!(
            find_msvc_link(&d, "arm64"),
            Some(d.join("VC/Tools/MSVC/14.44.35207/bin/HostARM64/arm64/link.exe"))
        );
        assert_eq!(find_msvc_link(&d, "x64"), None);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_build_tools_help_follows_only_a_build_tools_problem() {
        let ok_msvc = || Ok(Msvc::OnPath(PathBuf::from(r"C:\VS")));
        let ok_fxc = || Ok(PathBuf::from(r"C:\Kits\fxc.exe"));
        // Only rustup missing: on main the Build Tools text followed anyway.
        let rust = vec![Problem::rust("rustup is needed".into())];
        let e = verdict(rust, ok_msvc(), ok_fxc(), false).unwrap_err();
        assert!(e.contains("rustup is needed"), "{e}");
        assert!(!e.contains("winget"), "{e}");
        let e = verdict(vec![], ok_msvc(), Err("no Windows 10/11 SDK".into()), false).unwrap_err();
        assert!(
            e.contains("no Windows 10/11 SDK") && e.contains("winget"),
            "{e}"
        );
        let t = verdict(vec![], ok_msvc(), ok_fxc(), true).unwrap();
        assert!(t.added_target);
    }

    #[test]
    fn tools_are_found_on_a_path_with_spaces() {
        let d = scratch("path");
        let with_space = d.join("Microsoft Visual Studio").join("bin");
        touch(&with_space.join("cl.exe"));
        let path = std::env::join_paths([d.join("empty"), with_space.clone()]).unwrap();
        assert_eq!(
            find_on_path(Some(&path), "cl.exe"),
            Some(with_space.join("cl.exe"))
        );
        assert_eq!(find_on_path(Some(&path), "link.exe"), None);
        assert_eq!(find_on_path(None, "cl.exe"), None);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_help_names_the_workload_and_the_report_each_tool() {
        assert!(BUILD_TOOLS_HELP.contains("Desktop development with C++"));
        assert!(BUILD_TOOLS_HELP.contains("Microsoft.VisualStudio.Workload.VCTools"));
        let t = Tools {
            msvc: Msvc::Installed(PathBuf::from("C:/BuildTools/link.exe")),
            fxc: PathBuf::from("C:/Kits/fxc.exe"),
            added_target: true,
        };
        let r = t.report();
        assert!(r.contains("standard library added"), "{r}");
        assert!(r.contains("C:/BuildTools/link.exe") && r.contains("C:/Kits/fxc.exe"));
        assert_eq!(
            exe_path(Path::new("T")),
            Path::new("T")
                .join(TARGET)
                .join("release")
                .join("iridis.exe")
        );
    }
}
