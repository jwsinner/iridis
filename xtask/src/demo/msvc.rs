//! `cargo xtask demo windows` on Windows (ADR 1234): a native MSVC release build, in which
//! gpui's build script compiles the D3D11 shaders with the Windows SDK's `fxc.exe`.
//!
//! Before building, it checks what the build needs and names what is missing: rustup with
//! the `x86_64-pc-windows-msvc` standard library (added when missing), the MSVC compiler and
//! linker, and `fxc.exe` from the Windows SDK. Visual Studio Build Tools with the "Desktop
//! development with C++" workload provides the last two. The lookups mirror what cc and
//! gpui's build script do: `cl.exe`/`link.exe` on `PATH` (a Developer prompt) or the newest
//! Visual Studio with the x64 C++ tools (`vswhere.exe`), and `KitsRoot10` from the registry
//! (`reg query`) or the default `Windows Kits\10` folder.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{TARGET, linux};
use crate::util::{self, Res};

/// The Visual Studio component with the x64 MSVC compiler and linker.
const VC_COMPONENT: &str = "Microsoft.VisualStudio.Component.VC.Tools.x86.x64";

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

/// The x64 `link.exe` of a Visual Studio installation: the newest
/// `VC\Tools\MSVC\<version>\bin\Host<x64|arm64>\x64\link.exe`.
pub fn find_msvc_link(install: &Path) -> Option<PathBuf> {
    let tools = install.join("VC").join("Tools").join("MSVC");
    versions_newest_first(&tools).into_iter().find_map(|v| {
        ["Hostx64", "HostARM64", "Hostx86"]
            .iter()
            .map(|h| v.join("bin").join(h).join("x64").join("link.exe"))
            .find(|p| p.is_file())
    })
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

/// The MSVC tools: a Developer prompt's `PATH`, else `vswhere.exe`.
fn find_msvc() -> Result<Msvc, String> {
    let path = std::env::var_os("PATH");
    if let (Some(cl), Some(_)) = (
        find_on_path(path.as_deref(), "cl.exe"),
        find_on_path(path.as_deref(), "link.exe"),
    ) {
        return Ok(Msvc::OnPath(cl.parent().unwrap_or(&cl).to_path_buf()));
    }
    let vswhere = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    if !vswhere.is_file() {
        return Err(format!(
            "no Visual Studio or Build Tools found ({} is missing, and cl.exe is not on PATH)",
            vswhere.display()
        ));
    }
    let out = util::output(Command::new(&vswhere).args([
        "-latest",
        "-products",
        "*",
        "-requires",
        VC_COMPONENT,
        "-property",
        "installationPath",
        "-utf8",
    ]))?;
    let install = parse_vswhere(&out).ok_or_else(|| {
        "Visual Studio is installed, but without the C++ build tools \
         (\"Desktop development with C++\")"
            .to_owned()
    })?;
    find_msvc_link(&install).map(Msvc::Installed).ok_or_else(|| {
        format!(
            "{} has no x64 link.exe under VC\\Tools\\MSVC: add \"Desktop development with C++\" \
             in the Visual Studio Installer",
            install.display()
        )
    })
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

/// Everything the native build needs, or one error naming each missing piece and the fix.
pub fn check_prerequisites() -> Res<Tools> {
    let root = util::root();
    let mut missing = Vec::new();
    let added_target = match super::ensure_target(OsStr::new("rustup"), &root) {
        Ok(a) => a,
        Err(e) => {
            missing.push(e);
            false
        }
    };
    let msvc = find_msvc().map_err(|e| missing.push(e)).ok();
    let fxc = find_sdk_fxc().map_err(|e| missing.push(e)).ok();
    match (msvc, fxc) {
        (Some(msvc), Some(fxc)) if missing.is_empty() => Ok(Tools {
            msvc,
            fxc,
            added_target,
        }),
        _ => Err(format!(
            "the Windows build cannot start:\n  {}\n\n{BUILD_TOOLS_HELP}",
            missing.join("\n  ")
        )),
    }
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
        assert_eq!(find_msvc_link(&vs), None);
        touch(&vs.join("VC/Tools/MSVC/14.38.33130/bin/Hostx64/x64/link.exe"));
        // Newer, but only the x86 linker: skipped.
        touch(&vs.join("VC/Tools/MSVC/14.44.35207/bin/Hostx64/x86/link.exe"));
        assert_eq!(
            find_msvc_link(&vs),
            Some(vs.join("VC/Tools/MSVC/14.38.33130/bin/Hostx64/x64/link.exe"))
        );
        // An ARM64 PC's host tools that target x64 count.
        touch(&vs.join("VC/Tools/MSVC/14.50.1/bin/HostARM64/x64/link.exe"));
        assert_eq!(
            find_msvc_link(&vs),
            Some(vs.join("VC/Tools/MSVC/14.50.1/bin/HostARM64/x64/link.exe"))
        );
        let _ = fs::remove_dir_all(&vs);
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
