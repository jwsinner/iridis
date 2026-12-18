//! Network tests (gated: `IRIDIS_NET_TESTS=1`; they download ~85 MB and delete it).
//!
//! - `pins_match_publishers`: every pinned digest equals the publisher's list today.
//! - `clean_account_install` (Linux): a scratch HOME and a `PATH` without any Elixir or
//!   Erlang, the library fixture copied in; the doctor offers the recommended pair; the
//!   real install runs; resolution then finds it as the fallback layer, trusted, and
//!   `mix test` passes on the fixture with the IDE's environment only.
//!
//! `IRIDIS_NET_TESTS_KEEP=<dir>` uses (and keeps) that directory instead of a temporary one.

use ide_toolchain::catalog::{self, ChecksumSource};
use ide_toolchain::net::{self, HttpFetcher};
use ide_toolchain::platform;

fn enabled() -> bool {
    std::env::var_os("IRIDIS_NET_TESTS").is_some_and(|v| v == "1")
}

#[test]
fn pins_match_publishers() {
    if !enabled() {
        eprintln!("skipped: set IRIDIS_NET_TESTS=1");
        return;
    }
    let f = HttpFetcher::new();
    let mut lists: Vec<(String, String)> = Vec::new();
    let mut get = |url: &str| -> String {
        if let Some((_, t)) = lists.iter().find(|(u, _)| u == url) {
            return t.clone();
        }
        let t = net::get_text(&f, url, 8 << 20).unwrap();
        lists.push((url.to_owned(), t.clone()));
        t
    };
    let platforms = [
        platform::linux(platform::Arch::X86_64, platform::Libc::Glibc(2, 39), "").unwrap(),
        platform::linux(platform::Arch::Aarch64, platform::Libc::Glibc(2, 35), "").unwrap(),
        ide_toolchain::Platform::Macos {
            arch: platform::Arch::Aarch64,
        },
        ide_toolchain::Platform::Macos {
            arch: platform::Arch::X86_64,
        },
        ide_toolchain::Platform::Windows,
    ];
    let mut artifacts = Vec::new();
    for p in &platforms {
        for v in catalog::PINNED_OTP {
            artifacts.push(catalog::otp_artifact(p, v, None));
        }
    }
    for lp in &platforms[..2] {
        for v in catalog::PINNED_OTP {
            artifacts.push(catalog::otp_artifact(lp, v, Some("22.04")));
        }
    }
    for (v, otps) in catalog::PINNED_ELIXIR {
        for o in *otps {
            artifacts.push(catalog::elixir_artifact(
                &ide_mix::ElixirVersion::parse(v).unwrap(),
                *o,
            ));
        }
    }
    let mut checked = 0;
    for a in &artifacts {
        let pinned = a.pinned_sha256.expect(&a.url);
        let live = match &a.checksum {
            ChecksumSource::HexBuildsTxt { url, name } | ChecksumSource::ErlefCsv { url, name } => {
                catalog::digest_in_list(&get(url), name)
            }
            ChecksumSource::GithubDigest { api_url, asset } => {
                catalog::digest_in_github_release(&get(api_url), asset)
            }
            ChecksumSource::Sidecar { url } => catalog::digest_in_sidecar(&get(url)),
        };
        assert_eq!(live.as_deref(), Some(pinned), "{}", a.url);
        checked += 1;
    }
    eprintln!("{checked} pinned digests match the publishers");
}

/// The clean-account install (Linux: the only OS where this machine can run it).
#[cfg(target_os = "linux")]
mod clean_account {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use ide_mix::toolchain::Request;
    use ide_mix::{HostEnv, ToolKind, TrustStore};
    use ide_proc::{ExitInfo, StdioMode, Supervisor};
    use ide_toolchain::doctor::{self, Action};
    use ide_toolchain::{Cancel, Installer, Layout, Requested, install, platform};

    use super::{HttpFetcher, enabled};

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let p = e.path();
            let dst = to.join(e.file_name());
            if p.is_dir() {
                let name = e.file_name();
                if name == "_build" || name == "deps" {
                    continue;
                }
                copy_dir(&p, &dst);
            } else {
                std::fs::copy(&p, &dst).unwrap();
            }
        }
    }

    #[test]
    fn clean_account_install() {
        if !enabled() {
            eprintln!("skipped: set IRIDIS_NET_TESTS=1");
            return;
        }
        let keep = std::env::var_os("IRIDIS_NET_TESTS_KEEP").map(PathBuf::from);
        let base = keep.clone().unwrap_or_else(|| {
            std::env::temp_dir().join(format!("ide-toolchain-net-{}", std::process::id()))
        });
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let proj = home.join("work").join("library");
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/library");
        copy_dir(&fixtures, &proj);

        // A clean account: a PATH with only the system directories, a fresh HOME.
        let clean_path = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
        let env = HostEnv::from_vars([
            ("HOME", home.as_os_str()),
            ("PATH", clean_path.as_ref()),
            ("LANG", "C.UTF-8".as_ref()),
        ]);
        assert!(
            ide_mix::toolchain::find_on_path("elixir", clean_path.as_ref()).is_none()
                && ide_mix::toolchain::find_on_path("erl", clean_path.as_ref()).is_none(),
            "the system has Elixir or Erlang in {clean_path}; this test needs a machine without"
        );
        let layout = Layout::from_env(&env).unwrap();
        assert_eq!(layout.root, home.join(".elixir-install"));
        let sup = Supervisor::new();

        // 1. Detection: nothing usable; the doctor offers the recommended pair.
        let t0 = Instant::now();
        let mut req = Request::untrusted(&proj);
        req.env = env.clone();
        let tc = ide_toolchain::resolve::resolve(&sup, &req, Some(&layout));
        let installs = layout.discover();
        let requested = Requested::discover(Some(&proj), &env);
        let plat = platform::current();
        let r = doctor::report(&doctor::Input {
            toolchain: &tc,
            installs: &installs,
            layout: Some(&layout),
            requested: &requested,
            platform: &plat,
        });
        let detect = t0.elapsed();
        assert!(!tc.is_usable());
        assert_eq!(tc.spawned, 0);
        eprintln!(
            "detect (untrusted, nothing installed): {detect:?}\n{}",
            r.headline
        );
        let Some(Action::Install { selection, .. }) = r.actions.first().cloned() else {
            panic!("{:?}", r.actions)
        };

        // 2. The user clicks Install.
        let plat = plat.unwrap();
        let plan = install::plan(&selection, &plat, &layout, &installs);
        for l in plan.describe() {
            eprintln!("plan: {l}");
        }
        let fetcher = HttpFetcher::new();
        let installer = Installer {
            fetcher: &fetcher,
            sup: &sup,
            platform: &plat,
            cancel: Cancel::new(),
            check: true,
            timeout: Duration::from_secs(120),
            hex: true,
            env: env.clone(),
        };
        let t0 = Instant::now();
        let out = installer.run(&plan, &mut |_| {}).unwrap();
        eprintln!(
            "install: {:?} total, {} bytes, steps {:?}",
            t0.elapsed(),
            out.downloaded,
            out.timings
        );
        assert_eq!(out.installed.len(), 2);
        assert!(out.notes.is_empty(), "{:?}", out.notes);
        assert!(
            install::hex_installed(&env),
            "Hex was not installed into the scratch MIX_HOME"
        );
        // Downloads were deleted.
        let tmp: Vec<_> = std::fs::read_dir(layout.tmp_dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(tmp, vec![std::ffi::OsString::from(".iridis-install.lock")]);
        // Nothing written to the shell files.
        for f in [".bashrc", ".profile", ".zshrc", ".bash_profile"] {
            assert!(!home.join(f).exists(), "{f} was created");
        }

        // 3. Trusted resolution finds it as the fallback layer.
        let store = TrustStore::in_memory();
        let mut store = store;
        let token = store.trust(&proj, None).unwrap();
        let mut req = Request::trusted(&token);
        req.env = env.clone();
        let t0 = Instant::now();
        let tc = ide_toolchain::resolve::resolve(&sup, &req, Some(&layout));
        eprintln!(
            "resolve (trusted, fallback, probe included): {:?}\n{}",
            t0.elapsed(),
            tc.diagnostic_text()
        );
        assert!(tc.is_usable());
        assert_eq!(
            tc.elixir.as_ref().unwrap().method,
            ide_mix::Method::Installed
        );
        assert_eq!(
            tc.versions.elixir.as_ref().unwrap().to_string(),
            selection.elixir.to_string()
        );

        // 4. `mix test` with the IDE's environment for the toolchain, nothing else.
        let mix_home = home.join(".mix");
        let spec = tc
            .command(ToolKind::Mix)
            .unwrap()
            .arg("test")
            .cwd(&proj)
            .env("HOME", &home)
            .env("MIX_HOME", &mix_home)
            .env("MIX_ENV", "test")
            .env("LANG", "C.UTF-8")
            .stdin(StdioMode::Null)
            .stdout(StdioMode::Piped)
            .stderr(StdioMode::Piped);
        let t0 = Instant::now();
        let mut p = token.spawn(&sup, &spec).unwrap();
        let mut so = p.take_stdout().unwrap();
        let mut se = p.take_stderr().unwrap();
        let th = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut se, &mut s);
            s
        });
        let mut out_s = String::new();
        let _ = std::io::Read::read_to_string(&mut so, &mut out_s);
        let exit = p.wait().unwrap();
        let err_s = th.join().unwrap();
        eprintln!("mix test: {:?}\n{out_s}\n{err_s}", t0.elapsed());
        assert_eq!(exit, ExitInfo::Code(0), "mix test failed");
        // Elixir 1.20 prints `Result: 22 passed …`; older releases `… 0 failures`.
        assert!(
            out_s.contains(" passed") && !out_s.contains(" failed")
                || out_s.contains(" 0 failures"),
            "{out_s}"
        );

        if keep.is_none() {
            let _ = std::fs::remove_dir_all(&base);
        }
    }
}
