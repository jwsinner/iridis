//! Installer tests with a fake downloader and fake archives whose `Install`, `erl` and
//! `elixir` are tiny shell scripts (Unix only: they run through `/bin/sh`).
#![cfg(unix)]

use super::*;
use crate::extract::tests::{tar_gz_bytes, zip_bytes};
use crate::net::FakeFetcher;
use crate::platform::{Arch, Libc};
use ide_mix::ElixirVersion;

const OTP: &str = "99.1";
const EX: &str = "9.9.9";

fn platform() -> Platform {
    crate::platform::linux(Arch::X86_64, Libc::Glibc(2, 39), "ID=ubuntu").unwrap()
}

fn selection() -> Selection {
    Selection {
        otp: OTP.into(),
        elixir: ElixirVersion::parse(EX).unwrap(),
        elixir_otp: 99,
        reason: "test".into(),
        warnings: vec![],
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ide-toolchain-inst-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// OTP archive: `Install` records its arguments in `bin/erl` the way the real one writes
/// the final root; `erl` exits with `erl_exit`.
fn otp_tar(erl_exit: u8) -> Vec<u8> {
    let install = b"#!/bin/sh\n[ \"$1\" = -cross ] || exit 3\nmkdir -p bin\n\
        printf '#!/bin/sh\\n# ROOTDIR=%s\\nexit %s\\n' \"$3\" \"$ERL_EXIT\" > bin/erl\nchmod 755 bin/erl\n";
    let install = String::from_utf8_lossy(install).replace("$ERL_EXIT", &erl_exit.to_string());
    tar_gz_bytes(
        &format!("OTP-{OTP}"),
        &[
            ("Install", 0o755, install.as_bytes()),
            ("releases/99/OTP_VERSION", 0o644, b"99.1\n"),
        ],
    )
}

fn elixir_zip() -> Vec<u8> {
    zip_bytes(&[
        ("bin/elixir", 0o644, b"#!/bin/sh\necho 9.9.9\n"),
        ("bin/mix", 0o644, b"#!/bin/sh\n"),
        ("VERSION", 0o644, b"9.9.9"),
    ])
}

fn sha(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

struct World {
    root: PathBuf,
    layout: Layout,
    plan: Plan,
    otp_bytes: Vec<u8>,
    ex_bytes: Vec<u8>,
}

fn world(name: &str, erl_exit: u8) -> World {
    let root = tmp(name);
    let layout = Layout::new(&root);
    let plan = plan(&selection(), &platform(), &layout, &layout.discover());
    World {
        root,
        layout,
        plan,
        otp_bytes: otp_tar(erl_exit),
        ex_bytes: elixir_zip(),
    }
}

impl World {
    /// A fetcher serving both archives and their lists. `otp_list` is the builds.txt line
    /// for the 24.04 build line.
    fn fetcher(&self, otp_sha: &str, ex_sha: &str) -> FakeFetcher {
        let otp = &self.plan.items[0].artifact;
        let ex = &self.plan.items[1].artifact;
        FakeFetcher::default()
            .with(otp.url.clone(), self.otp_bytes.clone())
            .with(
                otp.checksum.url().to_owned(),
                format!("OTP-{OTP} abc 2026-12-09T00:00:00Z {otp_sha}\n"),
            )
            .with(ex.url.clone(), self.ex_bytes.clone())
            .with(
                ex.checksum.url().to_owned(),
                format!("{ex_sha}  elixir-otp-99.zip\n"),
            )
    }

    fn installer<'a>(
        &self,
        f: &'a FakeFetcher,
        sup: &'a Supervisor,
        p: &'a Platform,
    ) -> Installer<'a> {
        Installer {
            fetcher: f,
            sup,
            platform: p,
            cancel: Cancel::new(),
            check: true,
            timeout: Duration::from_secs(20),
            hex: false,
            env: ide_mix::HostEnv::current(),
        }
    }

    /// Everything under the root except the lock file.
    fn leftovers(&self) -> Vec<PathBuf> {
        fn walk(d: &Path, out: &mut Vec<PathBuf>) {
            if let Ok(rd) = fs::read_dir(d) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, out);
                    } else if !p.ends_with(".iridis-install.lock") {
                        out.push(p);
                    }
                }
            }
        }
        let mut v = Vec::new();
        walk(&self.root, &mut v);
        v
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn installs_verified_configured_and_checked() {
    let w = world("ok", 0);
    assert!(w.plan.describe()[0].contains("builds.hex.pm"));
    assert!(!w.plan.is_noop());
    let f = w.fetcher(&sha(&w.otp_bytes), &sha(&w.ex_bytes));
    let sup = Supervisor::new();
    let p = platform();
    let mut steps = Vec::new();
    let out = w
        .installer(&f, &sup, &p)
        .run(&w.plan, &mut |pr| {
            if steps.last() != Some(&pr.step) {
                steps.push(pr.step);
            }
        })
        .unwrap();
    assert_eq!(
        steps,
        vec![
            Step::Preparing,
            Step::Checksum,
            Step::Download,
            Step::Extract,
            Step::Configure,
            Step::Checksum,
            Step::Download,
            Step::Extract,
            Step::Commit,
            Step::Check
        ]
    );
    // OTP's Install got the final directory, not the staging one.
    let erl = fs::read_to_string(w.layout.otp_dir(OTP).join("bin/erl")).unwrap();
    assert!(
        erl.contains(&format!("ROOTDIR={}", w.layout.otp_dir(OTP).display())),
        "{erl}"
    );
    let exe = w
        .layout
        .elixir_dir(&selection().elixir, 99)
        .join("bin/elixir");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        fs::metadata(&exe).unwrap().permissions().mode() & 0o111,
        0o111
    );
    for d in [&out.otp_dir, &out.elixir_dir] {
        let m = layout::read_marker(d).unwrap();
        assert_eq!(m.state, MarkerState::Complete);
        assert!(matches!(
            m.verified,
            VerifiedBy::PublisherList { .. } | VerifiedBy::Sidecar { .. }
        ));
    }
    assert_eq!(out.installed.len(), 2);
    assert_eq!(
        out.downloaded,
        (w.otp_bytes.len() + w.ex_bytes.len()) as u64
    );
    // tmp holds only the lock.
    let tmp_files: Vec<_> = fs::read_dir(w.layout.tmp_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(
        tmp_files,
        vec![std::ffi::OsString::from(".iridis-install.lock")]
    );
    // Discovered as complete Iridis installs; a second plan is a no-op.
    let i = w.layout.discover();
    assert!(i.otp(OTP).unwrap().by_iridis);
    assert!(plan(&selection(), &p, &w.layout, &i).is_noop());
}

#[test]
fn checksum_mismatch_leaves_nothing() {
    let w = world("mismatch", 0);
    let f = w.fetcher(&sha(&w.otp_bytes), &sha(b"something else"));
    let sup = Supervisor::new();
    let p = platform();
    let e = w
        .installer(&f, &sup, &p)
        .run(&w.plan, &mut |_| {})
        .unwrap_err();
    assert!(matches!(e, InstallError::ChecksumMismatch { .. }), "{e}");
    assert!(e.to_string().contains("Nothing was installed"));
    assert_eq!(w.leftovers(), Vec::<PathBuf>::new());
}

#[test]
fn cancel_during_download_leaves_nothing() {
    let w = world("cancel", 0);
    let f = w.fetcher(&sha(&w.otp_bytes), &sha(&w.ex_bytes));
    let sup = Supervisor::new();
    let p = platform();
    let inst = w.installer(&f, &sup, &p);
    let c = inst.cancel.clone();
    let e = inst
        .run(&w.plan, &mut |pr| {
            if pr.step == Step::Download && pr.tool == Some(Tool::Elixir) {
                c.cancel();
            }
        })
        .unwrap_err();
    assert!(matches!(e, InstallError::Cancelled), "{e}");
    assert_eq!(w.leftovers(), Vec::<PathBuf>::new());
}

#[test]
fn failed_check_rolls_back_committed_dirs() {
    let w = world("check", 1);
    let f = w.fetcher(&sha(&w.otp_bytes), &sha(&w.ex_bytes));
    let sup = Supervisor::new();
    let p = platform();
    let e = w
        .installer(&f, &sup, &p)
        .run(&w.plan, &mut |_| {})
        .unwrap_err();
    assert!(
        matches!(
            e,
            InstallError::Check {
                tool: Tool::Otp,
                ..
            }
        ),
        "{e}"
    );
    assert!(!w.layout.otp_dir(OTP).exists());
    assert_eq!(w.leftovers(), Vec::<PathBuf>::new());
}

#[test]
fn existing_official_install_is_reused_and_kept() {
    let w = world("reuse", 0);
    // An install.sh OTP (no marker).
    let otp_dir = w.layout.otp_dir(OTP);
    fs::create_dir_all(otp_dir.join("bin")).unwrap();
    fs::write(otp_dir.join("bin/erl"), "#!/bin/sh\nexit 0\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(otp_dir.join("bin/erl"), fs::Permissions::from_mode(0o755)).unwrap();
    let pl = plan(&selection(), &platform(), &w.layout, &w.layout.discover());
    assert!(pl.items[0].present && !pl.items[1].present);
    // Elixir fails verification: the official OTP stays.
    let f = w.fetcher("0", &sha(b"bad"));
    let sup = Supervisor::new();
    let p = platform();
    assert!(w.installer(&f, &sup, &p).run(&pl, &mut |_| {}).is_err());
    assert!(otp_dir.join("bin/erl").is_file());
    // Now it succeeds and only Elixir is downloaded.
    let f = w.fetcher("0", &sha(&w.ex_bytes));
    let out = w.installer(&f, &sup, &p).run(&pl, &mut |_| {}).unwrap();
    assert_eq!(out.reused, vec![otp_dir.clone()]);
    assert!(layout::read_marker(&otp_dir).is_none());
    assert!(!f.requested().iter().any(|u| u.contains("OTP-99.1.tar.gz")));
}

#[test]
fn missing_checksum_refuses_and_falls_back_to_older_build_line() {
    let w = world("nochk", 0);
    let otp = &w.plan.items[0].artifact;
    assert!(otp.url.contains("ubuntu-24.04"));
    let alt = catalog::otp_artifact(&platform(), OTP, Some("22.04"));
    let ex = &w.plan.items[1].artifact;
    // 24.04's list lacks the version; 22.04's has it.
    let f = FakeFetcher::default()
        .with(otp.checksum.url().to_owned(), "OTP-1.0 a b c\n")
        .with(
            alt.checksum.url().to_owned(),
            format!("OTP-{OTP} a b {}\n", sha(&w.otp_bytes)),
        )
        .with(alt.url.clone(), w.otp_bytes.clone())
        .with(ex.url.clone(), w.ex_bytes.clone())
        .with(
            ex.checksum.url().to_owned(),
            format!("{}  x\n", sha(&w.ex_bytes)),
        );
    let sup = Supervisor::new();
    let p = platform();
    let out = w.installer(&f, &sup, &p).run(&w.plan, &mut |_| {}).unwrap();
    let m = layout::read_marker(&out.otp_dir).unwrap();
    assert!(m.url.contains("ubuntu-22.04"), "{}", m.url);

    // No list has it: refused, nothing installed.
    let w2 = world("nochk2", 0);
    let f = FakeFetcher::default()
        .with(otp.checksum.url().to_owned(), "")
        .with(alt.checksum.url().to_owned(), "")
        .with(
            catalog::otp_artifact(&platform(), OTP, Some("20.04"))
                .checksum
                .url()
                .to_owned(),
            "",
        );
    let e = w2
        .installer(&f, &sup, &p)
        .run(&w2.plan, &mut |_| {})
        .unwrap_err();
    assert!(matches!(e, InstallError::NoChecksum { .. }), "{e}");
    assert_eq!(w2.leftovers(), Vec::<PathBuf>::new());
}

#[test]
fn busy_and_leftovers() {
    let w = world("busy", 0);
    fs::create_dir_all(w.layout.tmp_dir()).unwrap();
    let lock = fs::File::create(w.layout.tmp_dir().join(".iridis-install.lock")).unwrap();
    lock.lock().unwrap();
    let f = w.fetcher(&sha(&w.otp_bytes), &sha(&w.ex_bytes));
    let sup = Supervisor::new();
    let p = platform();
    let e = w
        .installer(&f, &sup, &p)
        .run(&w.plan, &mut |_| {})
        .unwrap_err();
    assert!(matches!(e, InstallError::Busy));
    drop(lock);

    // Leftovers of a crashed run: a part file, a staging dir, a staged install.
    fs::write(w.layout.tmp_dir().join("x.zip.1.part"), b"x").unwrap();
    fs::create_dir_all(w.layout.tmp_dir().join("otp-1.1.staging/bin")).unwrap();
    let staged = w.layout.otp_dir("98.0");
    fs::create_dir_all(staged.join("bin")).unwrap();
    fs::write(staged.join("bin/erl"), b"").unwrap();
    layout::write_marker(
        &staged,
        &Marker {
            format: 1,
            tool: "otp".into(),
            version: "98.0".into(),
            url: "u".into(),
            sha256: "s".into(),
            verified: VerifiedBy::Pinned,
            installed_at: 0,
            state: MarkerState::Staged,
        },
    )
    .unwrap();
    w.installer(&f, &sup, &p).run(&w.plan, &mut |_| {}).unwrap();
    assert!(!staged.exists());
    assert!(!w.layout.tmp_dir().join("x.zip.1.part").exists());
    assert!(!w.layout.tmp_dir().join("otp-1.1.staging").exists());
}
