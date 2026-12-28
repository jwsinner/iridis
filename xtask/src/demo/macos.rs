//! `cargo xtask demo macos`: build `Iridis.app` on a Mac and package it (ADR 0374,
//! docs/demo/build-macos-locally.md).
//!
//! Runs on macOS only: the release build links against Apple's SDK and, by default,
//! compiles GPUI's Metal shaders with Xcode's `metal` (ADR 0371). The bundle layout,
//! `Info.plist` text and package contents are plain functions, tested on Linux.
//!
//! Output (`target/demo/` by default):
//! ```text
//! Iridis-demo-macos-<arch>/
//!   Iridis.app/Contents/{Info.plist, MacOS/iridis, Resources/THIRD-PARTY-NOTICES.txt}
//!   README.md                 docs/demo/README-macos.md
//!   THIRD-PARTY-NOTICES.txt   cargo xtask notices for the target
//!   sample_project/           the tracked files of fixtures/library
//! Iridis-demo-macos-<arch>.zip        ditto -c -k --keepParent of that folder
//! Iridis-demo-macos-<arch>.build.txt  commit, checks, hashes
//! ```

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::check_macos::MIN_MACOS;
use crate::util::{self, Res};

/// Bundle identifier; the same string the app passes GPUI as its `app_id`.
pub const BUNDLE_ID: &str = "dev.iridis.Iridis";
/// The executable inside `Contents/MacOS` (the cargo binary's name).
pub const EXECUTABLE: &str = "iridis";
/// The bundle's folder name.
pub const APP: &str = "Iridis.app";

/// Which binary to build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    /// Apple Silicon (`aarch64-apple-darwin`), the default.
    Arm64,
    /// Intel (`x86_64-apple-darwin`).
    X86_64,
    /// Both, joined with `lipo`.
    Universal,
}

impl Arch {
    /// Parses `--arch`.
    pub fn parse(s: &str) -> Res<Arch> {
        match s {
            "arm64" | "aarch64" | "aarch64-apple-darwin" => Ok(Arch::Arm64),
            "x86_64" | "x86-64" | "intel" | "x86_64-apple-darwin" => Ok(Arch::X86_64),
            "universal" => Ok(Arch::Universal),
            _ => Err(format!(
                "--arch {s:?}: expected arm64 (default), x86_64 or universal"
            )),
        }
    }

    /// The host's architecture.
    pub fn host() -> Arch {
        if cfg!(target_arch = "x86_64") {
            Arch::X86_64
        } else {
            Arch::Arm64
        }
    }

    /// The Rust targets to build.
    pub fn triples(self) -> &'static [&'static str] {
        match self {
            Arch::Arm64 => &["aarch64-apple-darwin"],
            Arch::X86_64 => &["x86_64-apple-darwin"],
            Arch::Universal => &["aarch64-apple-darwin", "x86_64-apple-darwin"],
        }
    }

    /// Name part of the package (`arm64`, `x86_64`, `universal`).
    pub fn label(self) -> &'static str {
        match self {
            Arch::Arm64 => "arm64",
            Arch::X86_64 => "x86_64",
            Arch::Universal => "universal",
        }
    }

    /// What `lipo -archs` prints for the finished binary.
    pub fn lipo_archs(self) -> &'static str {
        match self {
            Arch::Arm64 => "arm64",
            Arch::X86_64 => "x86_64",
            Arch::Universal => "x86_64 arm64",
        }
    }
}

/// Options of `demo macos`.
#[derive(Clone, Debug)]
pub struct MacOpts {
    /// `--arch`.
    pub arch: Arch,
    /// `--runtime-shaders`: GPUI compiles its Metal shaders at startup (no Xcode needed).
    pub runtime_shaders: bool,
    /// `--smoke`: start the built app once and wait for the first file to be visible.
    pub smoke: bool,
    /// `--out`.
    pub out: Option<PathBuf>,
    /// `--allow-dirty`.
    pub allow_dirty: bool,
}

/// The package's folder (and zip) name.
pub fn package_name(arch: Arch) -> String {
    format!("Iridis-demo-macos-{}", arch.label())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// `Contents/Info.plist`. `version` is the workspace version; `commit` goes into a custom
/// key so About boxes and crash reports can tell builds apart.
pub fn info_plist(version: &str, commit: &str, runtime_shaders: bool) -> String {
    let strings = [
        ("CFBundleDevelopmentRegion", "en"),
        ("CFBundleDisplayName", "Iridis"),
        ("CFBundleExecutable", EXECUTABLE),
        ("CFBundleIdentifier", BUNDLE_ID),
        ("CFBundleInfoDictionaryVersion", "6.0"),
        ("CFBundleName", "Iridis"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleShortVersionString", version),
        ("CFBundleVersion", version),
        ("IridisCommit", commit),
        (
            "IridisShaders",
            if runtime_shaders {
                "runtime"
            } else {
                "build-time"
            },
        ),
        (
            "LSApplicationCategoryType",
            "public.app-category.developer-tools",
        ),
        ("LSMinimumSystemVersion", MIN_MACOS),
    ];
    let bools = [
        ("NSHighResolutionCapable", true),
        // Lets a dual-GPU Intel Mac stay on the integrated GPU (GPUI picks the low-power
        // device when it can; ADR 0374).
        ("NSSupportsAutomaticGraphicsSwitching", true),
    ];
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    let mut keys: Vec<(&str, String)> = strings
        .iter()
        .map(|(k, v)| (*k, format!("\t<string>{}</string>", xml_escape(v))))
        .chain(
            bools
                .iter()
                .map(|(k, v)| (*k, format!("\t<{}/>", if *v { "true" } else { "false" }))),
        )
        .collect();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    for (k, v) in keys {
        s.push_str(&format!("\t<key>{k}</key>\n{v}\n"));
    }
    s.push_str("</dict>\n</plist>\n");
    s
}

/// One file of the package: path relative to the package folder, bytes, Unix mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `/`-separated path inside the package folder.
    pub path: String,
    /// Contents.
    pub data: Vec<u8>,
    /// Permission bits.
    pub mode: u32,
}

/// The package's files, in order: the bundle first, then the README, notices and sample.
/// `sample` holds `(path inside the sample project, bytes)`.
pub fn layout(
    binary: Vec<u8>,
    plist: &str,
    readme: &[u8],
    notices: &str,
    sample: Vec<(String, Vec<u8>)>,
) -> Vec<Entry> {
    let file = |path: String, data: Vec<u8>| Entry {
        path,
        data,
        mode: 0o644,
    };
    let mut v = vec![
        file(
            format!("{APP}/Contents/Info.plist"),
            plist.as_bytes().to_vec(),
        ),
        Entry {
            path: format!("{APP}/Contents/MacOS/{EXECUTABLE}"),
            data: binary,
            mode: 0o755,
        },
        // In the bundle too, so the notices stay with the app when it is moved to
        // /Applications on its own.
        file(
            format!("{APP}/Contents/Resources/{}", crate::notices::FILE_NAME),
            notices.as_bytes().to_vec(),
        ),
        file("README.md".into(), readme.to_vec()),
        file(
            crate::notices::FILE_NAME.into(),
            notices.as_bytes().to_vec(),
        ),
    ];
    // The licence goes in the bundle and next to it, as the notices do (ADR 1432).
    for (i, (name, text)) in super::LICENCE_FILES.into_iter().enumerate() {
        v.insert(
            3 + i,
            file(
                format!("{APP}/Contents/Resources/{name}"),
                text.as_bytes().to_vec(),
            ),
        );
    }
    for (name, text) in super::LICENCE_FILES {
        v.push(file(name.into(), text.as_bytes().to_vec()));
    }
    v.extend(
        sample
            .into_iter()
            .map(|(p, d)| file(format!("sample_project/{p}"), d)),
    );
    v
}

/// Writes `entries` under `dir` (which must not exist yet), with their modes.
pub fn write_tree(dir: &Path, entries: &[Entry]) -> Res<()> {
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    for e in entries {
        if e.path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
        {
            return Err(format!("bad package path {:?}", e.path));
        }
        let p = dir.join(&e.path);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        fs::write(&p, &e.data).map_err(|err| format!("{}: {err}", p.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p, fs::Permissions::from_mode(e.mode))
                .map_err(|err| format!("{}: {err}", p.display()))?;
        }
    }
    Ok(())
}

/// The tracked files of `fixtures/library`, byte-exact (fixtures are `-text` in git).
pub fn sample_files() -> Res<Vec<(String, Vec<u8>)>> {
    let root = util::root();
    let listed = util::output(util::git(&root).args(["ls-files", "-z", "--", "fixtures/library"]))?;
    let mut out = Vec::new();
    for path in listed.split('\0').filter(|p| !p.is_empty()) {
        let rel = path
            .strip_prefix("fixtures/library/")
            .ok_or_else(|| format!("unexpected path {path}"))?;
        let bytes = fs::read(root.join(path)).map_err(|e| format!("{path}: {e}"))?;
        out.push((rel.to_owned(), bytes));
    }
    Ok(out)
}

/// The fix for a missing Metal compiler, shown when the probe fails.
pub const METAL_HELP: &str = "GPUI's Metal shaders are compiled at build time with Xcode's \
`metal` compiler, which the Command Line Tools do not include. Either:
  1. install Xcode from the App Store, open it once, then run
       sudo xcode-select --switch /Applications/Xcode.app
       xcodebuild -downloadComponent MetalToolchain   # Xcode 26 and later
     and run this command again; or
  2. build without Xcode: cargo xtask demo macos --runtime-shaders
     (the shaders are then compiled each time the app starts: slower startup).";

/// The fix for missing Command Line Tools.
pub const CLT_HELP: &str = "Apple's Command Line Tools (C compiler, linker, macOS SDK) are \
needed to build any Rust GUI app on macOS. Install them with
  xcode-select --install
(or install Xcode), then run this command again.";

fn tool_ok(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run {program}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Checks what the build needs before spending minutes on it.
fn prerequisites(o: &MacOpts, work: &Path) -> Res<Vec<String>> {
    let mut report = Vec::new();
    let dev = tool_ok("xcode-select", &["-p"]).map_err(|e| format!("{e}\n\n{CLT_HELP}"))?;
    let sdk = tool_ok("xcrun", &["--sdk", "macosx", "--show-sdk-path"])
        .map_err(|e| format!("no macOS SDK: {e}\n\n{CLT_HELP}"))?;
    report.push(format!("developer dir {dev}; SDK {sdk}"));
    if let Some(list) = util::probe("rustup", &["target", "list", "--installed"]) {
        let missing: Vec<&str> = o
            .arch
            .triples()
            .iter()
            .copied()
            .filter(|t| !list.lines().any(|l| l.trim() == *t))
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "the Rust standard library for {} is not installed: run\n  rustup target add {}",
                missing.join(", "),
                missing.join(" ")
            ));
        }
    }
    if o.runtime_shaders {
        report.push("shaders: compiled at app startup (--runtime-shaders)".into());
    } else {
        // The same compiler and flags gpui_platform_apple's build script uses, on a tiny
        // kernel: about a second, and a clear message instead of a build-script panic.
        fs::create_dir_all(work).map_err(|e| format!("{}: {e}", work.display()))?;
        let src = work.join("probe.metal");
        fs::write(
            &src,
            "#include <metal_stdlib>\nusing namespace metal;\n\
             kernel void iridis_probe(device float *x [[buffer(0)]]) { x[0] = 1.0; }\n",
        )
        .map_err(|e| e.to_string())?;
        let air = work.join("probe.air");
        let src_s = src.to_string_lossy().into_owned();
        let air_s = air.to_string_lossy().into_owned();
        let min = format!("-mmacosx-version-min={MIN_MACOS}");
        tool_ok(
            "xcrun",
            &["-sdk", "macosx", "metal", &min, "-c", &src_s, "-o", &air_s],
        )
        .map_err(|e| format!("the Metal shader compiler does not work: {e}\n\n{METAL_HELP}"))?;
        let version =
            tool_ok("xcrun", &["-sdk", "macosx", "metal", "--version"]).unwrap_or_default();
        report.push(format!(
            "shaders: compiled at build time ({})",
            version.lines().next().unwrap_or("metal")
        ));
    }
    Ok(report)
}

fn build(o: &MacOpts, triple: &str) -> Res<PathBuf> {
    let root = util::root();
    let mut cmd = util::cargo();
    cmd.current_dir(&root)
        .args([
            "build",
            "--release",
            "--locked",
            "-p",
            "ide-ui",
            "--target",
            triple,
        ])
        .env("MACOSX_DEPLOYMENT_TARGET", MIN_MACOS);
    // Build-machine paths → neutral ones, as the Linux and Windows builds do (ADR 1211), so
    // the app holds no home folder or user name. The repo's cargo config sets no rustflags
    // for these to replace.
    let home = super::home()?;
    let cargo_home = super::env_dir("CARGO_HOME", || Ok(home.join(".cargo")))?;
    let rustup_home = super::env_dir("RUSTUP_HOME", || Ok(home.join(".rustup")))?;
    let target = util::target_dir();
    let maps = super::linux::remaps(&home, &cargo_home, &rustup_home, &root, &target);
    let rustflags: Vec<String> = maps
        .iter()
        .map(|(from, to)| format!("--remap-path-prefix={}={to}", from.display()))
        .collect();
    let cflags: Vec<String> = maps
        .iter()
        .map(|(from, to)| format!("-ffile-prefix-map={}={to}", from.display()))
        .collect();
    cmd.env("CARGO_ENCODED_RUSTFLAGS", rustflags.join("\x1f"))
        .env("CFLAGS", cflags.join(" "))
        .env("CXXFLAGS", cflags.join(" "));
    if o.runtime_shaders {
        cmd.args(["--features", "macos-runtime-shaders"]);
    }
    println!("running: MACOSX_DEPLOYMENT_TARGET={MIN_MACOS} {cmd:?}");
    util::run(&mut cmd, "cargo build")?;
    let exe = util::target_dir()
        .join(triple)
        .join("release")
        .join(EXECUTABLE);
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(format!(
            "the build finished but {} is missing",
            exe.display()
        ))
    }
}

/// Checks the finished binary: architectures, minimum OS, and no dylib outside the system.
fn check_binary(exe: &Path, arch: Arch) -> Res<Vec<String>> {
    let p = exe.to_string_lossy().into_owned();
    let mut report = Vec::new();
    let archs = tool_ok("lipo", &["-archs", &p]).map_err(|e| format!("lipo: {e}"))?;
    let mut got: Vec<&str> = archs.split_whitespace().collect();
    let mut want: Vec<&str> = arch.lipo_archs().split_whitespace().collect();
    got.sort_unstable();
    want.sort_unstable();
    if got != want {
        return Err(format!(
            "{p} has architectures {archs:?}, expected {want:?}"
        ));
    }
    report.push(format!("architectures: {archs}"));
    let loads = tool_ok("otool", &["-l", &p]).map_err(|e| format!("otool -l: {e}"))?;
    let minos: Vec<&str> = loads
        .lines()
        .filter_map(|l| l.trim().strip_prefix("minos "))
        .collect();
    if minos.iter().any(|m| *m != MIN_MACOS) {
        return Err(format!(
            "minimum macOS in the binary is {minos:?}, expected {MIN_MACOS}"
        ));
    }
    report.push(format!("minimum macOS: {}", minos.join(", ")));
    if let Ok(bytes) = fs::read(exe) {
        let traces = super::linux::private_traces(&bytes, &super::linux::build_identity());
        if !traces.is_empty() {
            // A warning only: the build remaps the paths it knows (ADR 1211); a trace here is
            // one it missed.
            report.push(format!(
                "WARNING privacy: the binary holds this Mac's home folder or user name \
                 ({} places, e.g. {})",
                traces.len(),
                traces[0].1
            ));
        }
    }
    let libs = tool_ok("otool", &["-L", &p]).map_err(|e| format!("otool -L: {e}"))?;
    let foreign: Vec<&str> = libs
        .lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().next())
        .filter(|l| !l.starts_with("/usr/lib/") && !l.starts_with("/System/Library/"))
        .filter(|l| !l.ends_with(':'))
        .collect();
    if !foreign.is_empty() {
        report.push(format!(
            "WARNING links libraries outside macOS itself (the app will not run on a Mac \
             without them): {foreign:?}"
        ));
    } else {
        report.push("libraries: macOS system libraries and frameworks only".into());
    }
    Ok(report)
}

/// Starts the app on the sample project with a fresh profile and waits for the first file
/// to be visible (the trace phases the perf harness reads).
fn smoke(pkg: &Path, work: &Path) -> Res<Vec<String>> {
    let exe = pkg.join(APP).join("Contents/MacOS").join(EXECUTABLE);
    let sample = pkg.join("sample_project");
    let trace = work.join("smoke-trace.json");
    let data = work.join("smoke-data");
    let _ = fs::remove_file(&trace);
    let _ = fs::remove_dir_all(&data);
    let start = Instant::now();
    let mut child = Command::new(&exe)
        .arg(&sample)
        .arg(sample.join("lib/sample_bank.ex"))
        .env("IRIDIS_TRACE", &trace)
        .env("IRIDIS_TRACE_EXIT_AFTER", "editor.file_visible")
        .env("IRIDIS_DATA_DIR", &data)
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", exe.display()))?;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if start.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "the app did not reach editor.file_visible within 60 s; its log is in {}",
                data.join("logs").display()
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !status.success() {
        return Err(format!(
            "the app exited with {status}; its log is in {}",
            data.join("logs").display()
        ));
    }
    let phases = crate::perf::e2e::read_trace(&trace)?;
    let ms = |name: &str| phases.get(name).map(|ns| *ns as f64 / 1e6);
    let mut report = vec![format!(
        "smoke: started, showed the sample file and quit in {:.1} s",
        start.elapsed().as_secs_f64()
    )];
    for name in ["ui.first_frame", "editor.file_visible"] {
        if let Some(t) = ms(name) {
            report.push(format!("smoke: {name} at {t:.1} ms after process start"));
        }
    }
    if let Ok(Some(r)) = crate::perf::e2e::read_renderer(&trace) {
        report.push(format!("smoke: renderer {r}"));
    }
    Ok(report)
}

/// `demo macos`.
pub fn run(o: &MacOpts) -> Res<()> {
    if !cfg!(target_os = "macos") {
        return Err(
            "demo macos runs on a Mac: the build needs Apple's SDK (and, by default, \
                    Xcode's Metal compiler). On Linux, `cargo xtask check-macos` type-checks \
                    the macOS code."
                .into(),
        );
    }
    let root = util::root();
    let commit = util::rev_parse(&root, "HEAD")?;
    let dirty = util::is_dirty(&root);
    if dirty && !o.allow_dirty {
        return Err(
            "the working tree has uncommitted changes: commit them, or pass \
                    --allow-dirty (the app then matches no commit)"
                .into(),
        );
    }
    let out_dir = std::path::absolute(
        o.out
            .clone()
            .unwrap_or_else(|| util::target_dir().join("demo")),
    )
    .map_err(|e| e.to_string())?;
    let work = util::target_dir().join("demo/macos-work");
    let mut report = prerequisites(o, &work)?;
    for line in &report {
        println!("{line}");
    }

    let mut bins = Vec::new();
    for triple in o.arch.triples() {
        bins.push(build(o, triple)?);
    }
    let binary_path = if let [one] = bins.as_slice() {
        one.clone()
    } else {
        let joined = work.join(EXECUTABLE);
        fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let mut lipo = Command::new("lipo");
        lipo.arg("-create").arg("-output").arg(&joined).args(&bins);
        util::run(&mut lipo, "lipo")?;
        joined
    };
    report.extend(check_binary(&binary_path, o.arch)?);

    let name = package_name(o.arch);
    let pkg = out_dir.join(&name);
    if pkg.exists() {
        fs::remove_dir_all(&pkg).map_err(|e| format!("{}: {e}", pkg.display()))?;
    }
    let version = env!("CARGO_PKG_VERSION");
    let plist = info_plist(version, &commit, o.runtime_shaders);
    let notices = crate::notices::generate(o.arch.triples()[0])?;
    let readme = fs::read(root.join("docs/demo/README-macos.md")).map_err(|e| e.to_string())?;
    let binary = fs::read(&binary_path).map_err(|e| e.to_string())?;
    let entries = layout(binary, &plist, &readme, &notices, sample_files()?);
    write_tree(&pkg, &entries)?;

    let app = pkg.join(APP);
    let plist_path = app.join("Contents/Info.plist");
    tool_ok("plutil", &["-lint", &plist_path.to_string_lossy()])
        .map_err(|e| format!("Info.plist: {e}"))?;
    // Ad-hoc signature: enough to run on the Mac that built it (Apple Silicon requires
    // every binary to be signed). Developer ID signing and notarization are F-01.
    let app_s = app.to_string_lossy().into_owned();
    tool_ok(
        "codesign",
        &["--force", "--sign", "-", "--timestamp=none", &app_s],
    )
    .map_err(|e| format!("codesign: {e}"))?;
    tool_ok("codesign", &["--verify", "--strict", "--verbose=2", &app_s])
        .map_err(|e| format!("codesign --verify: {e}"))?;
    report.push("signature: ad-hoc, verified (codesign --verify --strict)".into());

    let zip = out_dir.join(format!("{name}.zip"));
    let _ = fs::remove_file(&zip);
    let mut ditto = Command::new("ditto");
    ditto
        .args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
        .arg(&pkg)
        .arg(&zip);
    util::run(&mut ditto, "ditto")?;
    let zip_len = fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
    // After zipping, so a run of the app cannot change what was packaged.
    if o.smoke {
        report.extend(smoke(&pkg, &work)?);
    }

    let summary = format!(
        "{name}\ncommit {commit}{}\n{} entries\nzip {zip_len} bytes\n{}\n",
        if dirty {
            " (with uncommitted changes)"
        } else {
            ""
        },
        entries.len(),
        report.join("\n")
    );
    let side = out_dir.join(format!("{name}.build.txt"));
    fs::write(&side, &summary).map_err(|e| format!("{}: {e}", side.display()))?;
    for line in &report {
        println!("{line}");
    }
    println!(
        "\nbuilt {}\n  open it:  open \"{}\"\n  zip:      {}",
        app.display(),
        app.display(),
        zip.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arch_parsing_and_names() {
        assert_eq!(Arch::parse("arm64").unwrap(), Arch::Arm64);
        assert_eq!(Arch::parse("x86_64").unwrap(), Arch::X86_64);
        assert_eq!(
            Arch::parse("universal").unwrap().triples(),
            ["aarch64-apple-darwin", "x86_64-apple-darwin"]
        );
        assert!(Arch::parse("ppc").is_err());
        assert_eq!(package_name(Arch::Arm64), "Iridis-demo-macos-arm64");
    }

    #[test]
    fn plist_has_the_keys_launch_services_needs() {
        let p = info_plist("0.0.1", "abc<&>", false);
        for (k, v) in [
            ("CFBundleExecutable", "iridis"),
            ("CFBundleIdentifier", BUNDLE_ID),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleShortVersionString", "0.0.1"),
            ("LSMinimumSystemVersion", MIN_MACOS),
            ("IridisCommit", "abc&lt;&amp;&gt;"),
            ("IridisShaders", "build-time"),
        ] {
            let pair = format!("\t<key>{k}</key>\n\t<string>{v}</string>\n");
            assert!(p.contains(&pair), "{k}: {p}");
        }
        assert!(p.contains("<key>NSHighResolutionCapable</key>\n\t<true/>"));
        assert!(p.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist"));
        assert!(p.ends_with("</dict>\n</plist>\n"));
        // Keys are sorted, as plutil writes them, so diffs between builds stay small.
        let keys: Vec<&str> = p
            .lines()
            .filter_map(|l| l.trim().strip_prefix("<key>")?.strip_suffix("</key>"))
            .collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        assert_eq!(keys, sorted);
        assert!(info_plist("0.0.1", "c", true).contains("<string>runtime</string>"));
    }

    #[test]
    fn layout_and_tree() {
        let sample = vec![
            ("mix.exs".to_owned(), b"defmodule".to_vec()),
            ("lib/a.ex".to_owned(), b"x".to_vec()),
        ];
        let entries = layout(
            b"\xcf\xfa\xed\xfe".to_vec(),
            &info_plist("0.0.1", "c", false),
            b"# readme",
            "notices",
            sample,
        );
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "Iridis.app/Contents/Info.plist",
                "Iridis.app/Contents/MacOS/iridis",
                "Iridis.app/Contents/Resources/THIRD-PARTY-NOTICES.txt",
                "Iridis.app/Contents/Resources/LICENSE",
                "Iridis.app/Contents/Resources/NOTICE",
                "README.md",
                "THIRD-PARTY-NOTICES.txt",
                "LICENSE",
                "NOTICE",
                "sample_project/mix.exs",
                "sample_project/lib/a.ex",
            ]
        );
        assert_eq!(entries[1].mode, 0o755);
        assert!(entries.iter().filter(|e| e.mode == 0o755).count() == 1);

        let dir = util::target_dir().join("xtask-test-demo-macos");
        let _ = fs::remove_dir_all(&dir);
        write_tree(&dir, &entries).unwrap();
        let exe = dir.join("Iridis.app/Contents/MacOS/iridis");
        assert_eq!(fs::read(&exe).unwrap(), b"\xcf\xfa\xed\xfe");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&exe).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }
        assert_eq!(fs::read(dir.join("sample_project/lib/a.ex")).unwrap(), b"x");
        // Refuses to write over an existing package and odd paths.
        assert!(write_tree(&dir, &entries).is_err());
        let _ = fs::remove_dir_all(&dir);
        let bad = [Entry {
            path: "../x".into(),
            data: Vec::new(),
            mode: 0o644,
        }];
        assert!(write_tree(&dir, &bad).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sample_is_the_library_fixture() {
        let files = sample_files().unwrap();
        assert!(files.iter().any(|(p, _)| p == "mix.exs"));
        assert!(files.iter().any(|(p, _)| p == "lib/sample_bank.ex"));
    }

    #[test]
    fn readme_exists_and_refuses_off_mac() {
        assert!(util::root().join("docs/demo/README-macos.md").is_file());
        if !cfg!(target_os = "macos") {
            let o = MacOpts {
                arch: Arch::Arm64,
                runtime_shaders: false,
                smoke: false,
                out: None,
                allow_dirty: true,
            };
            assert!(run(&o).unwrap_err().contains("runs on a Mac"));
        }
    }
}
