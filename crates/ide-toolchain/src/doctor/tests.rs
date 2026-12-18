//! Doctor model and resolution fallback against fake installations (files only: untrusted
//! resolution reads versions from files and runs nothing). Unix: the fakes rely on the
//! executable bit.
#![cfg(unix)]

use super::*;
use crate::layout::Layout;
use crate::platform::{Arch, Libc};
use ide_mix::HostEnv;
use ide_mix::toolchain::Request;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

pub(crate) struct Tmp(pub PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn tmp(name: &str) -> Tmp {
    let d = std::env::temp_dir().join(format!("ide-toolchain-doc-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

fn exe(p: &Path) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A fake Elixir root and OTP root with the version files resolution reads.
pub(crate) fn fake_pair(elixir_root: &Path, otp_root: &Path, elixir: &str, otp: &str) {
    for t in ["elixir", "mix", "iex"] {
        exe(&elixir_root.join("bin").join(t));
    }
    fs::write(elixir_root.join("VERSION"), elixir).unwrap();
    exe(&otp_root.join("bin/erl"));
    let major = otp.split('.').next().unwrap();
    fs::create_dir_all(otp_root.join("releases").join(major)).unwrap();
    fs::write(
        otp_root.join("releases/start_erl.data"),
        format!("17.1.3 {major}"),
    )
    .unwrap();
    fs::write(
        otp_root.join("releases").join(major).join("OTP_VERSION"),
        otp,
    )
    .unwrap();
}

fn platform() -> Result<Platform, PlatformError> {
    crate::platform::linux(Arch::X86_64, Libc::Glibc(2, 39), "ID=ubuntu")
}

struct Case {
    _t: Tmp,
    proj: PathBuf,
    env: HostEnv,
    layout: Layout,
}

fn case(name: &str) -> Case {
    let t = tmp(name);
    let proj = t.0.join("proj");
    fs::create_dir_all(&proj).unwrap();
    let home = t.0.join("home");
    fs::create_dir_all(&home).unwrap();
    let env = HostEnv::from_vars([
        ("HOME", home.as_os_str()),
        ("PATH", t.0.join("emptybin").as_os_str()),
    ]);
    let layout = Layout::new(home.join(".elixir-install"));
    Case {
        _t: t,
        proj,
        env,
        layout,
    }
}

impl Case {
    fn doctor(&self) -> (Report, ide_mix::Toolchain) {
        let mut req = Request::untrusted(&self.proj);
        req.env = self.env.clone();
        let tc = crate::resolve::resolve(&ide_proc::Supervisor::new(), &req, Some(&self.layout));
        assert_eq!(tc.spawned, 0);
        let installs = self.layout.discover();
        let requested = Requested::discover(Some(&self.proj), &self.env);
        let p = platform();
        let r = report(&Input {
            toolchain: &tc,
            installs: &installs,
            layout: Some(&self.layout),
            requested: &requested,
            platform: &p,
        });
        (r, tc)
    }
}

#[test]
fn nothing_found_offers_the_recommended_pair() {
    let c = case("none");
    let (r, tc) = c.doctor();
    assert_eq!(r.health, Health::Missing);
    assert!(r.untrusted);
    assert!(r.headline.contains("needed"), "{}", r.headline);
    let Some(Action::Install {
        selection,
        suggested_by: None,
        pinned: true,
    }) = r.actions.first()
    else {
        panic!("{:?}", r.actions)
    };
    assert_eq!(
        selection.label(),
        "Elixir 1.20.5 (OTP 29 build) on Erlang/OTP 29.2"
    );
    let text = text(&r, &tc);
    assert!(text.contains("action: install Elixir 1.20.5"), "{text}");
}

#[test]
fn project_request_is_suggested_with_its_file() {
    let c = case("req");
    fs::write(c.proj.join(".tool-versions"), "elixir 1.19.7-otp-28\n").unwrap();
    let (r, _) = c.doctor();
    assert_eq!(
        r.requested,
        vec!["Elixir 1.19.7-otp-28 requested by .tool-versions"]
    );
    let Some(Action::Install {
        selection,
        suggested_by: Some(by),
        ..
    }) = r
        .actions
        .iter()
        .find(|a| matches!(a, Action::Install { .. }))
    else {
        panic!("{:?}", r.actions)
    };
    assert_eq!(
        (selection.otp.as_str(), selection.elixir_otp),
        ("28.5.0.10", 28)
    );
    assert!(by.ends_with(".tool-versions"));

    // A version only the online lists know.
    fs::write(c.proj.join(".tool-versions"), "elixir 1.18.4\n").unwrap();
    let (r, _) = c.doctor();
    assert!(
        matches!(&r.actions[0], Action::LookUpAndInstall { requested, .. } if requested == "Elixir 1.18.4"),
        "{:?}",
        r.actions
    );
    // `system` cannot be installed: the recommended pair instead.
    fs::write(c.proj.join(".tool-versions"), "elixir system\n").unwrap();
    let (r, _) = c.doctor();
    assert!(matches!(
        &r.actions[0],
        Action::Install {
            suggested_by: None,
            ..
        }
    ));
}

#[test]
fn installed_toolchain_is_used_as_fallback() {
    let c = case("fallback");
    let ex = ide_mix::ElixirVersion::parse("1.20.5").unwrap();
    fake_pair(
        &c.layout.elixir_dir(&ex, 29),
        &c.layout.otp_dir("29.2"),
        "1.20.5",
        "29.2",
    );
    let (r, tc) = c.doctor();
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    assert_eq!(tc.elixir.as_ref().unwrap().method, Method::Installed);
    assert!(
        tc.problems
            .iter()
            .any(|p| p.kind == ProblemKind::UsingInstalled && p.severity == Severity::Info)
    );
    // PATH for every spawned process starts with the chosen bin directories.
    let path = &tc.env.iter().find(|(k, _)| k == "PATH").unwrap().1;
    let first: Vec<_> = std::env::split_paths(path).take(2).collect();
    assert_eq!(first[0], c.layout.elixir_dir(&ex, 29).join("bin"));
    assert_eq!(first[1], c.layout.otp_dir("29.2").join("bin"));
    assert_eq!(r.health, Health::Attention);
    assert_eq!(r.tools[0].source, "~/.elixir-install");
    assert!(r.actions.contains(&Action::AddToShellProfile));
    assert!(r.installs[0].starts_with("Elixir 1.20.5 (OTP 29 build)"));
}

#[test]
fn existing_path_toolchain_is_used_as_is() {
    let c = case("path");
    let bin = c._t.0.join("sys");
    fake_pair(&bin.join("elixir"), &bin.join("otp"), "1.20.5", "29.2");
    // An installed pair exists too: it must not win over a working PATH toolchain.
    let ex = ide_mix::ElixirVersion::parse("1.19.7").unwrap();
    fake_pair(
        &c.layout.elixir_dir(&ex, 28),
        &c.layout.otp_dir("28.5.0.10"),
        "1.19.7",
        "28.5.0.10",
    );
    let path = std::env::join_paths([bin.join("elixir/bin"), bin.join("otp/bin")]).unwrap();
    let c = Case {
        env: HostEnv::from_vars([
            ("HOME", c.layout.root.parent().unwrap().as_os_str()),
            ("PATH", path.as_os_str()),
        ]),
        ..c
    };
    let (r, tc) = c.doctor();
    assert_eq!(tc.elixir.as_ref().unwrap().method, Method::Inherited);
    assert_eq!(r.health, Health::Ready, "{:?}", r.problems);
    assert!(r.actions.is_empty(), "{:?}", r.actions);
    assert_eq!(r.expert, ExpertSupport::Yes);
}
