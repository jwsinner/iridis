//! `cargo xtask check-macos`: type-check and lint the workspace for macOS from Linux, without
//! Apple's SDK (ADR 0373).
//!
//! `cargo check` never links, so the only things a darwin check needs from Apple are what
//! build scripts ask for:
//! - **C sources** (tree-sitter and its grammars, through the `cc` crate). A stub `cc`
//!   writes an empty object wherever `-o` points and a stub `ar` writes an empty archive.
//!   No SDK header is read: the stubs never look at their input. `SDKROOT` points to an
//!   empty directory so `cc` does not ask `xcrun` for one.
//! - **GPUI's Metal shaders.** `gpui_platform_apple`'s build script is compiled for the
//!   build host and does its work only when the host is macOS, so on Linux it writes
//!   nothing, and the crate's `include_bytes!(OUT_DIR/shaders.metallib)` (or
//!   `include_str!(OUT_DIR/stitched_shaders.metal)` with `runtime_shaders`) fails. A
//!   `RUSTC_WRAPPER` creates empty files there, for that crate only, before rustc runs.
//!
//! Every Rust crate of the workspace and its dependencies is then type-checked and
//! linted for the darwin target exactly as on a Mac. Not covered: linking, the C code
//! itself, the Metal shaders, and anything at run time. The stub outputs live in their
//! own target directory (`<target>/check-macos`), so nothing built here can be linked.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::util::{self, Res};

/// Usage of `cargo xtask check-macos`.
pub const USAGE: &str = "usage: cargo xtask check-macos [opts]

  Type-check and clippy (-D warnings) the workspace for macOS, from Linux, with no
  Apple SDK: stub cc/ar for the C build scripts, empty Metal shader placeholders.
      --target <triple>      aarch64-apple-darwin (default) or x86_64-apple-darwin
      --check                cargo check instead of cargo clippy -D warnings
      --skip-runtime-shaders skip the second pass with ide-ui's macos-runtime-shaders
      --target-dir <dir>     default <target>/check-macos

See docs/demo/build-macos-locally.md.";

/// The darwin targets this command knows.
pub const TARGETS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];

/// Options of `check-macos`.
#[derive(Default)]
pub struct Opts {
    /// `--target`.
    pub target: Option<String>,
    /// `--check`.
    pub check_only: bool,
    /// `--skip-runtime-shaders`.
    pub skip_runtime_shaders: bool,
    /// `--target-dir`.
    pub target_dir: Option<PathBuf>,
}

/// The stub C compiler: an empty file wherever `-o` points.
pub const STUB_CC: &str = r#"#!/bin/sh
# cargo xtask check-macos: stub C compiler for darwin targets. Writes an empty file
# wherever -o points and reads nothing (no SDK headers are used). cargo check never links.
out=""; prev=""
for a in "$@"; do
  if [ "$prev" = "-o" ]; then out="$a"; fi
  case "$a" in -o?*) out="${a#-o}";; esac
  prev="$a"
done
if [ -n "$out" ]; then : > "$out"; fi
exit 0
"#;

/// The stub archiver: an empty `ar` archive as the first non-option argument after the
/// operation letters.
pub const STUB_AR: &str = r#"#!/bin/sh
# cargo xtask check-macos: stub archiver. Writes an empty archive and reads nothing.
[ $# -gt 0 ] && shift
for a in "$@"; do
  case "$a" in -*) ;; *) printf '!<arch>\n' > "$a"; exit 0;; esac
done
exit 0
"#;

/// The rustc wrapper: empty Metal shader outputs for `gpui_platform_apple`, then rustc
/// (through the user's own wrapper, if one was set).
pub const STUB_WRAPPER: &str = r#"#!/bin/sh
# cargo xtask check-macos: rustc wrapper. gpui_platform_apple's build script only runs on a
# macOS host; give its include_bytes!/include_str! empty files so the crate type-checks.
if [ -n "$OUT_DIR" ] && [ "$CARGO_PKG_NAME" = gpui_platform_apple ]; then
  mkdir -p "$OUT_DIR"
  [ -e "$OUT_DIR/shaders.metallib" ] || : > "$OUT_DIR/shaders.metallib"
  [ -e "$OUT_DIR/stitched_shaders.metal" ] || : > "$OUT_DIR/stitched_shaders.metal"
fi
if [ -n "$IRIDIS_CHECK_MACOS_INNER_WRAPPER" ]; then
  exec "$IRIDIS_CHECK_MACOS_INNER_WRAPPER" "$@"
fi
exec "$@"
"#;

/// The macOS release Iridis is built for (`LSMinimumSystemVersion`): GPUI compiles its
/// Metal library with `-mmacosx-version-min=12.0` (ADR 0374).
pub const MIN_MACOS: &str = "12.0";

/// `CC_aarch64_apple_darwin` style: the target with `-` replaced by `_`.
fn target_var(prefix: &str, target: &str) -> String {
    format!("{prefix}_{}", target.replace('-', "_"))
}

/// The environment of the checking cargo, given the stub directory.
pub fn stub_env(target: &str, stubs: &Path) -> Vec<(String, PathBuf)> {
    let cc = stubs.join("cc");
    vec![
        (target_var("CC", target), cc.clone()),
        (target_var("CXX", target), cc),
        (target_var("AR", target), stubs.join("ar")),
        ("SDKROOT".into(), stubs.join("sdk")),
        ("MACOSX_DEPLOYMENT_TARGET".into(), PathBuf::from(MIN_MACOS)),
        ("RUSTC_WRAPPER".into(), stubs.join("rustc-wrapper")),
    ]
}

/// Writes the stub programs into `dir` (executable) and the empty `sdk/`.
pub fn write_stubs(dir: &Path) -> Res<()> {
    fs::create_dir_all(dir.join("sdk")).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, text) in [
        ("cc", STUB_CC),
        ("ar", STUB_AR),
        ("rustc-wrapper", STUB_WRAPPER),
    ] {
        let p = dir.join(name);
        fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    Ok(())
}

fn installed_targets() -> Option<String> {
    util::probe("rustup", &["target", "list", "--installed"])
}

/// Runs `check-macos`.
pub fn cmd(o: Opts) -> Res<()> {
    let target = o.target.as_deref().unwrap_or(TARGETS[0]);
    if !TARGETS.contains(&target) {
        return Err(format!(
            "--target must be one of {}\n\n{USAGE}",
            TARGETS.join(", ")
        ));
    }
    if cfg!(windows) {
        return Err("check-macos uses shell-script stubs: run it on Linux or macOS".into());
    }
    if let Some(list) = installed_targets()
        && !list.lines().any(|l| l.trim() == target)
    {
        return Err(format!(
            "the Rust standard library for {target} is not installed: run `rustup target add \
             {target}` (Rust's own std, no Apple SDK)"
        ));
    }
    let root = util::root();
    let target_dir = o
        .target_dir
        .clone()
        .unwrap_or_else(|| util::target_dir().join("check-macos"));
    let target_dir = std::path::absolute(&target_dir).map_err(|e| e.to_string())?;
    let stubs = target_dir.join("stub");
    // On a Mac the real toolchain is there: no stubs.
    let env = if cfg!(target_os = "macos") {
        Vec::new()
    } else {
        write_stubs(&stubs)?;
        stub_env(target, &stubs)
    };
    let inner = std::env::var_os("RUSTC_WRAPPER").filter(|v| !v.is_empty());

    let mut passes: Vec<Vec<String>> = vec![vec!["--workspace".into()]];
    if !o.skip_runtime_shaders {
        passes.push(
            ["-p", "ide-ui", "--features", "macos-runtime-shaders"]
                .map(String::from)
                .to_vec(),
        );
    }
    for pass in passes {
        let mut cmd = util::cargo();
        cmd.current_dir(&root)
            .arg(if o.check_only { "check" } else { "clippy" })
            .args(["--locked", "--all-targets", "--target", target])
            .args(&pass)
            .env("CARGO_TARGET_DIR", &target_dir);
        if !o.check_only {
            cmd.args(["--", "-D", "warnings"]);
        }
        for (k, v) in &env {
            cmd.env(k, v);
        }
        if let Some(w) = &inner
            && !env.is_empty()
        {
            cmd.env("IRIDIS_CHECK_MACOS_INNER_WRAPPER", w);
        }
        println!("check-macos: {}", describe(&cmd));
        util::run(&mut cmd, "check-macos")?;
    }
    println!(
        "check-macos: {target} type-checks{} (not linked; C code and Metal shaders not \
         compiled)",
        if o.check_only {
            ""
        } else {
            " and is clippy-clean"
        }
    );
    Ok(())
}

fn describe(cmd: &Command) -> String {
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    format!("cargo {}", args.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_names_the_target() {
        let env = stub_env("aarch64-apple-darwin", Path::new("/s"));
        let get = |k: &str| {
            env.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.to_str().unwrap().to_owned())
        };
        assert_eq!(get("CC_aarch64_apple_darwin").as_deref(), Some("/s/cc"));
        assert_eq!(get("AR_aarch64_apple_darwin").as_deref(), Some("/s/ar"));
        assert_eq!(get("SDKROOT").as_deref(), Some("/s/sdk"));
        assert_eq!(get("MACOSX_DEPLOYMENT_TARGET").as_deref(), Some(MIN_MACOS));
    }

    /// `status()` of a stub this process has just written. While another test thread
    /// forks, its child holds the stub's write handle until it execs, and exec of the stub
    /// then fails with "Text file busy" (ETXTBSY): wait and try again.
    #[cfg(unix)]
    trait BusyRetry {
        fn status_retrying(&mut self) -> std::process::ExitStatus;
    }

    #[cfg(unix)]
    impl BusyRetry for Command {
        fn status_retrying(&mut self) -> std::process::ExitStatus {
            let mut tries = 0;
            loop {
                match self.status() {
                    Err(e) if e.raw_os_error() == Some(26) && tries < 50 => {
                        tries += 1;
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    r => return r.unwrap(),
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn stubs_write_empty_outputs_and_read_nothing() {
        let dir = util::target_dir().join(format!("xtask-test-check-macos-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        write_stubs(&dir).unwrap();
        // The "source" does not exist: the stub must not read it.
        let obj = dir.join("lib.o");
        let st = Command::new(dir.join("cc"))
            .args(["-O2", "-arch", "arm64", "-c", "/nonexistent/lib.c", "-o"])
            .arg(&obj)
            .status_retrying();
        assert!(st.success());
        assert_eq!(fs::read(&obj).unwrap(), b"");
        let joined = dir.join("joined.o");
        let mut flag = std::ffi::OsString::from("-o");
        flag.push(&joined);
        assert!(
            Command::new(dir.join("cc"))
                .arg(flag)
                .status_retrying()
                .success()
        );
        assert!(joined.is_file());
        let lib = dir.join("libx.a");
        let st = Command::new(dir.join("ar"))
            .args(["cq"])
            .arg(&lib)
            .arg(&obj)
            .status_retrying();
        assert!(st.success());
        assert_eq!(fs::read(&lib).unwrap(), b"!<arch>\n");
        // The wrapper creates the shader placeholders for gpui_platform_apple only.
        let out = dir.join("out");
        let st = Command::new(dir.join("rustc-wrapper"))
            .arg("true")
            .env("OUT_DIR", &out)
            .env("CARGO_PKG_NAME", "gpui_platform_apple")
            .env_remove("IRIDIS_CHECK_MACOS_INNER_WRAPPER")
            .status_retrying();
        assert!(st.success());
        assert!(out.join("shaders.metallib").is_file());
        assert!(out.join("stitched_shaders.metal").is_file());
        let other = dir.join("other");
        Command::new(dir.join("rustc-wrapper"))
            .arg("true")
            .env("OUT_DIR", &other)
            .env("CARGO_PKG_NAME", "tree-sitter")
            .status_retrying();
        assert!(!other.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
