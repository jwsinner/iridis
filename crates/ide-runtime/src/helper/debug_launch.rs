//! `+D` on the VMs the IDE starts, so the debugger attaches without a restart (DBG-09;
//! ADRs 0910, 0911).
//!
//! OTP 29's `erl_debugger` works only in an emulator started with `+D` (ADR 0491). The flag
//! costs nothing measurable while nothing is instrumented (`debug.idle_overhead`, ADR 0916),
//! so every app VM the IDE starts gets it by default: Run, Run in IEx, the Phoenix server
//! and run configurations. OTP 27 and 28 refuse to start with it ("bad flag"), so it is
//! added only when the project's OTP is 29 or later, and only when the user's setting
//! `debug.enable_on_launch` is on (or the user asked for Debug).
//!
//! The flag goes in front of the `ERL_AFLAGS` the VM would get. The user's own value is
//! kept as it is: nothing is replaced or reordered, and a trailing `-extra` cannot swallow
//! the flag. A `+D` the user already set in `ERL_AFLAGS`, `ERL_ZFLAGS` or
//! `ELIXIR_ERL_OPTIONS` is left alone (and not added twice). The runtime helper later
//! appends its own `-pa … -s iridis_helper start` (ADR 0105), and restores this value for
//! the VMs the app starts itself.
//!
//! Pure functions: the runtime service, the terminal's run configurations and the gated
//! tests build their command the same way.

use std::ffi::OsStr;

use ide_proc::CommandSpec;

use super::launch::effective_erl_aflags;

/// The oldest OTP the debugger runs on (ADR 0491).
pub const MIN_OTP: u32 = 29;

/// The emulator flag.
pub const FLAG: &str = "+D";

/// Where erlexec and the `elixir` script read emulator flags from, in the order checked.
pub const FLAG_VARS: [&str; 3] = ["ERL_AFLAGS", "ERL_ZFLAGS", "ELIXIR_ERL_OPTIONS"];

/// Why a VM is started without `+D`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoDebug {
    /// The setting `debug.enable_on_launch` is off.
    Setting,
    /// The project's OTP is older than 29 (the version found), or not known (`None`).
    Otp(Option<String>),
    /// Run Plain: the VM runs without the runtime helper, so nothing could attach.
    Plain,
}

/// What a launch did about `+D`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugFlag {
    /// `+D` was put in front of `ERL_AFLAGS`.
    Added,
    /// The user's own flags already have it.
    Present,
    /// Started without it.
    Off(NoDebug),
}

impl DebugFlag {
    /// The VM was started with `+D`.
    pub fn on(&self) -> bool {
        matches!(self, DebugFlag::Added | DebugFlag::Present)
    }
}

/// Whether `+D` goes on a launch: `wanted` (the setting, Run Plain, or an explicit Debug)
/// and the project's OTP (`major`, `full`).
pub fn plan(
    wanted: Result<(), NoDebug>,
    major: Option<u32>,
    full: Option<&str>,
) -> Result<(), NoDebug> {
    wanted?;
    match major {
        Some(m) if m >= MIN_OTP => Ok(()),
        Some(_) => Err(NoDebug::Otp(full.map(str::to_owned))),
        None => Err(NoDebug::Otp(None)),
    }
}

/// `spec` with `+D` when `plan` allows it, and what was done.
pub fn apply(spec: CommandSpec, plan: Result<(), NoDebug>) -> (CommandSpec, DebugFlag) {
    if has_flag(&spec) {
        return (spec, DebugFlag::Present);
    }
    match plan {
        Ok(()) => (with_flag(spec), DebugFlag::Added),
        Err(why) => (spec, DebugFlag::Off(why)),
    }
}

/// `spec` with `+D` in front of the `ERL_AFLAGS` it would inherit (once).
pub fn with_flag(spec: CommandSpec) -> CommandSpec {
    if has_flag(&spec) {
        return spec;
    }
    // Built as an `OsString`: a value that is not UTF-8 is kept as it is, never dropped.
    let mut value = std::ffi::OsString::from(FLAG);
    if let Some(existing) = effective_erl_aflags(&spec)
        && !existing.to_string_lossy().trim().is_empty()
    {
        value.push(" ");
        value.push(&existing);
    }
    spec.env("ERL_AFLAGS", value)
}

/// Whether the VM of `spec` gets `+D` from its own or the inherited environment.
pub fn has_flag(spec: &CommandSpec) -> bool {
    FLAG_VARS.iter().any(|k| {
        let v = match spec.get_env(k) {
            Some(v) => v.map(OsStr::to_owned),
            None => std::env::var_os(k),
        };
        v.as_deref()
            .and_then(OsStr::to_str)
            .is_some_and(|v| v.split_whitespace().any(|f| f == FLAG))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aflags(s: &CommandSpec) -> Option<&str> {
        s.get_env("ERL_AFLAGS").flatten().and_then(OsStr::to_str)
    }

    #[test]
    fn the_flag_goes_first_and_once_and_keeps_the_users_value() {
        let s = with_flag(
            CommandSpec::new("mix").env("ERL_AFLAGS", "-kernel shell_history enabled -extra x"),
        );
        assert_eq!(
            aflags(&s),
            Some("+D -kernel shell_history enabled -extra x")
        );
        let again = with_flag(s);
        assert_eq!(
            aflags(&again),
            Some("+D -kernel shell_history enabled -extra x")
        );
        let bare = with_flag(CommandSpec::new("mix").env("ERL_AFLAGS", "  "));
        assert_eq!(aflags(&bare), Some("+D"));
    }

    #[test]
    fn a_users_own_plus_d_anywhere_is_left_alone() {
        for var in FLAG_VARS {
            let s = CommandSpec::new("mix").env(var, "+S 2 +D");
            let (s, how) = apply(s, Ok(()));
            assert_eq!(how, DebugFlag::Present, "{var}");
            if var != "ERL_AFLAGS" {
                assert_eq!(aflags(&s), None, "{var}: nothing added");
            }
        }
        // `+DS` or `+Dfoo` are not `+D`.
        let s = CommandSpec::new("mix")
            .env("ERL_AFLAGS", "+DS 1")
            .env("ERL_ZFLAGS", "")
            .env("ELIXIR_ERL_OPTIONS", "");
        assert!(!has_flag(&s));
    }

    #[test]
    fn plan_needs_the_setting_and_otp_29() {
        assert_eq!(plan(Ok(()), Some(29), Some("29.2")), Ok(()));
        assert_eq!(plan(Ok(()), Some(30), None), Ok(()));
        assert_eq!(
            plan(Ok(()), Some(28), Some("28.5.0.10")),
            Err(NoDebug::Otp(Some("28.5.0.10".into())))
        );
        assert_eq!(plan(Ok(()), None, None), Err(NoDebug::Otp(None)));
        assert_eq!(
            plan(Err(NoDebug::Setting), Some(29), Some("29.2")),
            Err(NoDebug::Setting)
        );
        assert_eq!(
            plan(Err(NoDebug::Plain), Some(29), None),
            Err(NoDebug::Plain)
        );
    }

    #[test]
    fn apply_says_what_it_did() {
        let clean = || {
            CommandSpec::new("mix")
                .env("ERL_AFLAGS", "")
                .env("ERL_ZFLAGS", "")
                .env("ELIXIR_ERL_OPTIONS", "")
        };
        let (s, how) = apply(clean(), Ok(()));
        assert_eq!((aflags(&s), how), (Some("+D"), DebugFlag::Added));
        let (s, how) = apply(clean(), Err(NoDebug::Setting));
        assert_eq!((aflags(&s), how.on()), (Some(""), false));
        assert!(DebugFlag::Present.on() && !DebugFlag::Off(NoDebug::Plain).on());
    }
}
