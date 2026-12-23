//! Starting a VM the debugger can attach to (DBG-10, DBG-09; ADRs 0551, 0910).
//!
//! The engine needs OTP 29 or later and an emulator started with `+D` (ADR 0491). Every app
//! VM gets `+D` on OTP 29+ (`ide_runtime::helper::debug_launch`, with the user's own
//! `ERL_AFLAGS` kept), so Debug attaches to a running app without a restart. A Debug start
//! checks the project's OTP first (no VM is started when it is older; the panel offers the
//! toolchain page). Trust is checked before any of this (G9): an untrusted folder starts
//! nothing.

/// The oldest OTP the debugger runs on (ADR 0491).
pub const MIN_OTP: u32 = ide_runtime::helper::debug_launch::MIN_OTP;

/// Whether the debugger can run on the project's OTP: `Ok`, or the version found.
pub fn otp_check(major: Option<u32>, full: Option<&str>) -> Result<(), Option<String>> {
    match major {
        Some(m) if m >= MIN_OTP => Ok(()),
        Some(_) => Err(full.map(str::to_owned)),
        None => Err(None),
    }
}

/// The Mix task that boots a run configuration's command, for the job queue's hold on the
/// build root (as `runtime_ui::boot_task` does for the app's own command): `phx.server` of
/// `mix phx.server` or `iex -S mix phx.server`; `run` when none is named.
pub fn boot_task_of(args: &[String]) -> (String, Vec<String>) {
    let mut a: &[String] = args;
    if a.first().is_some_and(|x| x == "-S") && a.get(1).is_some_and(|x| x == "mix") {
        a = &a[2..];
    }
    match a.split_first() {
        Some((task, rest)) if !task.starts_with('-') => (task.clone(), rest.to_vec()),
        _ => ("run".to_owned(), Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn otp_gate() {
        assert_eq!(otp_check(Some(29), Some("29.2")), Ok(()));
        assert_eq!(
            otp_check(Some(27), Some("27.3.4")),
            Err(Some("27.3.4".into()))
        );
        assert_eq!(otp_check(None, None), Err(None));
    }

    #[test]
    fn boot_tasks() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(boot_task_of(&v(&["phx.server"])).0, "phx.server");
        assert_eq!(
            boot_task_of(&v(&["-S", "mix", "phx.server"])).0,
            "phx.server"
        );
        assert_eq!(boot_task_of(&v(&["-S", "mix"])).0, "run");
        assert_eq!(
            boot_task_of(&v(&["run", "--no-halt"])),
            ("run".into(), v(&["--no-halt"]))
        );
    }
}
