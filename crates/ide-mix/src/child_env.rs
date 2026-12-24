//! Which of the IDE's own environment variables a toolchain child inherits (EXP-07,
//! ADR 1081).
//!
//! Children inherit the IDE's environment, then [`Toolchain::env`](crate::toolchain::Toolchain)
//! applies on top. Most inherited variables are the user's intent and must reach Mix the
//! way they reach `mix` in a terminal (`MIX_HOME`, `HEX_HOME`, `ERL_LIBS`, `ERL_AFLAGS`,
//! `MIX_DEPS_PATH`, `HEX_OFFLINE`, ...). Two kinds do not:
//!
//! - [`TOOLCHAIN_DENY`], for every toolchain child: variables that make the resolved
//!   toolchain's `erl` boot a different OTP than the one the doctor resolved.
//! - [`expert_removals`], for Expert only: Expert is a release with its own runtime (a
//!   Burrito binary), and its engine is a Mix project Expert builds in `.expert/`. The
//!   IDE's Erlang flags, release variables and Mix build variables are about the user's
//!   own runtime and builds, and break or redirect Expert's (expert-lsp/expert#664,
//!   #211).

use std::ffi::{OsStr, OsString};

use ide_proc::CommandSpec;

/// Removed from every toolchain child (Mix jobs, the probe, tests, the formatter runner,
/// terminals, Expert). OTP's own `erl` script boots `$ERL_ROOTDIR` instead of the root it
/// lives in when the variable is set, so an inherited one runs another OTP than the doctor
/// resolved (MX-02). OTP 27 and later find their own root, so nothing needs it.
pub const TOOLCHAIN_DENY: &[&str] = &["ERL_ROOTDIR"];

/// Removed from Expert's environment: Erlang flags and code paths that would apply to
/// Expert's own runtime, and the variables Erlang's launcher sets for itself.
const EXPERT_DENY: &[&str] = &[
    "ERL_ROOTDIR",
    "ERL_LIBS",
    "ERL_AFLAGS",
    "ERL_FLAGS",
    "ERL_ZFLAGS",
    "ERL_INETRC",
    "ERLEXEC_DIR",
    "ROOTDIR",
    "BINDIR",
    "EMU",
    "PROGNAME",
    // A secret Expert never needs (it publishes nothing).
    "HEX_API_KEY",
];

/// Prefixes removed from Expert's environment, except [`EXPERT_ALLOW`].
const EXPERT_DENY_PREFIX: &[&str] = &["RELEASE_", "MIX_"];

/// Kept for Expert although a prefix matches: they say what the project is, so Expert must
/// see the project as `mix` in a terminal does. `MIX_EXS` is not kept: a value left in the
/// IDE's environment would point Expert at another project than the one open (lead, ADR 1081).
const EXPERT_ALLOW: &[&str] = &["MIX_DEPS_PATH", "MIX_TARGET"];

fn eq(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn starts(name: &str, prefix: &str) -> bool {
    name.len() >= prefix.len()
        && if cfg!(windows) {
            name[..prefix.len()].eq_ignore_ascii_case(prefix)
        } else {
            name.starts_with(prefix)
        }
}

/// Whether Expert must not inherit `name` from the IDE.
pub fn expert_denies(name: &str) -> bool {
    if EXPERT_ALLOW.iter().any(|a| eq(name, a)) {
        return false;
    }
    EXPERT_DENY.iter().any(|d| eq(name, d))
        || EXPERT_DENY_PREFIX
            .iter()
            .any(|p| name.is_char_boundary(p.len()) && starts(name, p))
}

/// The names among `inherited` (the IDE's environment) that Expert's spawn removes, in
/// order. Apply them before the toolchain's own variables, which win.
pub fn expert_removals<'a>(inherited: impl IntoIterator<Item = &'a OsStr>) -> Vec<OsString> {
    let mut out: Vec<OsString> = inherited
        .into_iter()
        .filter(|n| n.to_str().is_some_and(expert_denies))
        .map(OsStr::to_owned)
        .collect();
    out.dedup();
    out
}

/// The variables that say whether and where a BEAM writes `erl_crash.dump`.
const CRASH_DUMP_VARS: [&str; 2] = ["ERL_CRASH_DUMP", "ERL_CRASH_DUMP_SECONDS"];

/// For a VM that does Iridis's own work (Credo, Dialyzer, Mix jobs, the probe, the
/// formatter runner, docs, generators, macro expansion, Expert; ADR 1200):
/// `ERL_CRASH_DUMP_SECONDS=0`, so it writes no `erl_crash.dump`. Such a VM's working
/// directory is the project, and when Iridis dies its output pipes close under it: the next
/// line it prints fails, the error it then prints fails too, and the VM halts with a dump in
/// the project. A dump of a tool's VM is no use to the user either way. Left alone when the
/// user chose (`ERL_CRASH_DUMP` or `ERL_CRASH_DUMP_SECONDS` set on `spec`, or inherited
/// from Iridis's environment). The user's own programs (Run, IEx, tests, the debugger,
/// terminals) keep OTP's default.
pub fn no_crash_dump(spec: CommandSpec) -> CommandSpec {
    no_crash_dump_with(spec, |n| std::env::var_os(n))
}

fn no_crash_dump_with(
    spec: CommandSpec,
    inherited: impl Fn(&str) -> Option<OsString>,
) -> CommandSpec {
    let chosen = CRASH_DUMP_VARS.iter().any(|n| match spec.get_env(n) {
        Some(v) => v.is_some_and(|v| !v.is_empty()),
        None => inherited(n).is_some_and(|v| !v.is_empty()),
    });
    if chosen {
        spec
    } else {
        spec.env("ERL_CRASH_DUMP_SECONDS", "0")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expert_policy() {
        for n in [
            "ERL_ROOTDIR",
            "ERL_LIBS",
            "ERL_AFLAGS",
            "ERL_FLAGS",
            "ERL_ZFLAGS",
            "ERL_INETRC",
            "ROOTDIR",
            "RELEASE_ROOT",
            "RELEASE_COOKIE",
            "MIX_ENV",
            "MIX_HOME",
            "MIX_ARCHIVES",
            "MIX_BUILD_PATH",
            "MIX_BUILD_ROOT",
            "MIX_OS_DEPS_COMPILE_PARTITION_COUNT",
            "MIX_PATH",
            "MIX_EXS",
            "HEX_API_KEY",
        ] {
            assert!(expert_denies(n), "{n} reaches Expert");
        }
        for n in [
            "PATH",
            "HOME",
            "LANG",
            "MIX_DEPS_PATH",
            "MIX_TARGET",
            "HEX_HOME",
            "HEX_OFFLINE",
            "HEX_MIRROR",
            "HEX_CACERTS_PATH",
            "ELIXIR_ERL_OPTIONS",
            "ERL_CRASH_DUMP",
            "MIX",
            "RELEASE",
        ] {
            assert!(!expert_denies(n), "{n} is removed from Expert");
        }
        let env: Vec<OsString> = ["PATH", "ERL_LIBS", "MIX_TARGET", "MIX_ENV"]
            .into_iter()
            .map(OsString::from)
            .collect();
        assert_eq!(
            expert_removals(env.iter().map(OsString::as_os_str)),
            [OsString::from("ERL_LIBS"), OsString::from("MIX_ENV")]
        );
    }

    #[test]
    fn tool_vms_write_no_crash_dump_unless_the_user_chose() {
        let seconds = |spec: &CommandSpec| {
            spec.get_env("ERL_CRASH_DUMP_SECONDS")
                .map(|v| v.map(|v| v.to_string_lossy().into_owned()))
        };
        let none = |_: &str| None;
        let zero = Some(Some("0".to_owned()));
        let s = no_crash_dump_with(CommandSpec::new("mix"), none);
        assert_eq!(seconds(&s), zero);
        // Set on the command, or inherited from Iridis's environment: the user's.
        let s = no_crash_dump_with(CommandSpec::new("mix").env("ERL_CRASH_DUMP", "/d"), none);
        assert_eq!(seconds(&s), None);
        let s = no_crash_dump_with(
            CommandSpec::new("mix").env("ERL_CRASH_DUMP_SECONDS", "9"),
            none,
        );
        assert_eq!(seconds(&s), Some(Some("9".to_owned())));
        let s = no_crash_dump_with(CommandSpec::new("mix"), |n| {
            (n == "ERL_CRASH_DUMP").then(|| OsString::from("/d"))
        });
        assert_eq!(seconds(&s), None);
        // An empty value is no choice; a cleared environment inherits nothing.
        let s = no_crash_dump_with(CommandSpec::new("mix").env("ERL_CRASH_DUMP", ""), none);
        assert_eq!(seconds(&s), zero);
        let s = no_crash_dump_with(CommandSpec::new("mix").env_clear(), |_| {
            Some(OsString::from("/d"))
        });
        assert_eq!(seconds(&s), zero);
    }

    #[test]
    fn toolchain_children_keep_the_users_variables() {
        assert_eq!(TOOLCHAIN_DENY, ["ERL_ROOTDIR"]);
    }
}
