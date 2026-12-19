//! Application and module names, checked the way the generators check them (ADR 0481), so
//! the wizard says what is wrong before anything runs.
//!
//! - App names: `^[a-z][a-z0-9_]*$` (`mix new`, `mix phx.new`), not one of Mix's
//!   `reserved_application_names/0` nor an application already on the code path (Elixir's
//!   and OTP's, and the Mix archives the wizard uses), and not `server` or `table`
//!   (`phx.new`'s own reserved names).
//! - Module names: `^[A-Z]\w*(\.[A-Z]\w*)*$` with ASCII `\w`, and not an Elixir standard
//!   library module (`mix new` checks the whole name, `phx.new` every prefix).
//!
//! The generator still has the last word: a name these tables miss fails the generate, and
//! its message is shown with nothing left behind.

use std::fmt;

/// Why a name was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameError {
    /// Empty.
    Empty,
    /// The app name's format.
    AppFormat,
    /// Reserved by Mix or OTP, or an application on the code path.
    AppReserved(String),
    /// The module name's format.
    ModuleFormat,
    /// An Elixir module of that name exists.
    ModuleTaken(String),
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Enter a name"),
            Self::AppFormat => {
                f.write_str("Use lowercase letters, digits and underscores, starting with a letter")
            }
            Self::AppReserved(n) => write!(f, "\"{n}\" is used by Erlang/OTP, Elixir or Mix"),
            Self::ModuleFormat => {
                f.write_str("Use an Elixir alias such as MyApp or MyCompany.MyApp")
            }
            Self::ModuleTaken(m) => write!(f, "{m} is an Elixir module; choose another name"),
        }
    }
}

/// Mix's `reserved_application_names/0` (Elixir 1.20), `phx.new`'s `@reserved_app_names`,
/// and applications on every toolchain's code path: OTP's and Elixir's, Hex, and the Mix
/// archives the wizard installs.
const RESERVED_APPS: &[&str] = &[
    // Command line flags with several arguments.
    "boot_var",
    "compile",
    "config",
    "configfd",
    "env",
    "pa",
    "pz",
    "path",
    "run",
    "s",
    "setcookie",
    // OTP.
    "otp",
    "asn1",
    "common_test",
    "compiler",
    "crypto",
    "debugger",
    "dialyzer",
    "diameter",
    "edoc",
    "eldap",
    "erl_docgen",
    "erl_interface",
    "erts",
    "et",
    "eunit",
    "ftp",
    "inets",
    "jinterface",
    "kernel",
    "megaco",
    "mnesia",
    "observer",
    "odbc",
    "os_mon",
    "parsetools",
    "public_key",
    "reltool",
    "runtime_tools",
    "sasl",
    "snmp",
    "ssh",
    "ssl",
    "stdlib",
    "syntax_tools",
    "tftp",
    "toolbar",
    "tools",
    "typer",
    "wx",
    "xmerl",
    // Elixir.
    "eex",
    "elixir",
    "ex_unit",
    "iex",
    "logger",
    "mix",
    // phx.new.
    "server",
    "table",
    // Archives on the code path when the generators run.
    "hex",
    "phx_new",
    "igniter_new",
];

/// Top-level modules of Elixir's standard library (`lib/*/ebin/Elixir.*.beam` of Elixir
/// 1.20, without exception modules nobody would type) and of the archives.
const TAKEN_MODULES: &[&str] = &[
    "Access",
    "Agent",
    "Application",
    "Atom",
    "Base",
    "Behaviour",
    "Bitwise",
    "Calendar",
    "Code",
    "Collectable",
    "Config",
    "Date",
    "DateTime",
    "Dict",
    "Duration",
    "DynamicSupervisor",
    "EEx",
    "Enum",
    "Enumerable",
    "Exception",
    "ExUnit",
    "File",
    "Float",
    "Function",
    "GenEvent",
    "GenServer",
    "HashDict",
    "HashSet",
    "Hex",
    "IEx",
    "IO",
    "Igniter",
    "Inspect",
    "Integer",
    "JSON",
    "Kernel",
    "Keyword",
    "List",
    "Logger",
    "Macro",
    "Map",
    "MapSet",
    "Mix",
    "Module",
    "NaiveDateTime",
    "Node",
    "OptionParser",
    "PartitionSupervisor",
    "Path",
    "Phx",
    "Port",
    "Process",
    "Protocol",
    "Range",
    "Record",
    "Regex",
    "Registry",
    "Set",
    "Stream",
    "String",
    "StringIO",
    "Supervisor",
    "System",
    "Task",
    "Time",
    "Tuple",
    "URI",
    "Version",
];

/// Checks an application name (also the folder name).
pub fn validate_app(name: &str) -> Result<(), NameError> {
    let b = name.as_bytes();
    let Some(first) = b.first() else {
        return Err(NameError::Empty);
    };
    if !first.is_ascii_lowercase()
        || !b
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
    {
        return Err(NameError::AppFormat);
    }
    if RESERVED_APPS.contains(&name) {
        return Err(NameError::AppReserved(name.to_owned()));
    }
    Ok(())
}

/// Checks a module name. With `every_prefix` (`phx.new`), `Enum.Shop` is refused because
/// `Enum` exists; without it (`mix new`) only the whole name is checked.
pub fn validate_module(name: &str, every_prefix: bool) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    let ok = name.split('.').all(|seg| {
        let b = seg.as_bytes();
        b.first().is_some_and(u8::is_ascii_uppercase)
            && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
    });
    if !ok {
        return Err(NameError::ModuleFormat);
    }
    let first = name.split('.').next().unwrap_or(name);
    let taken = if every_prefix || !name.contains('.') {
        TAKEN_MODULES.contains(&first)
    } else {
        false
    };
    if taken {
        return Err(NameError::ModuleTaken(first.to_owned()));
    }
    Ok(())
}

/// `Macro.camelize/1` for an app name: `my_app` → `MyApp`, `app2_x` → `App2X`.
pub fn camelize(app: &str) -> String {
    let mut out = String::with_capacity(app.len());
    let mut up = true;
    for c in app.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// `Macro.underscore/1` for a module name, as `mix new` names the main file:
/// `MyApp` → `my_app`, `Foo.Bar` → `foo/bar`, `HTTPClient` → `http_client`.
pub fn underscore(module: &str) -> String {
    let mut out = String::with_capacity(module.len() + 4);
    for (si, seg) in module.split('.').enumerate() {
        if si > 0 {
            out.push('/');
        }
        let cs: Vec<char> = seg.chars().collect();
        for (i, &c) in cs.iter().enumerate() {
            if c.is_ascii_uppercase() {
                let prev = i.checked_sub(1).map(|j| cs[j]);
                let next = cs.get(i + 1).copied();
                let boundary = match prev {
                    None => false,
                    Some(p) if p.is_ascii_lowercase() || p.is_ascii_digit() => true,
                    Some(p) if p.is_ascii_uppercase() => {
                        next.is_some_and(|n| n.is_ascii_lowercase())
                    }
                    _ => false,
                };
                if boundary {
                    out.push('_');
                }
                out.push(c.to_ascii_lowercase());
            } else {
                out.push(c);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_names_follow_mix_new() {
        assert_eq!(validate_app("my_app"), Ok(()));
        assert_eq!(validate_app("a1_b2"), Ok(()));
        assert_eq!(validate_app(""), Err(NameError::Empty));
        for bad in ["MyApp", "1app", "_app", "my-app", "my app", "é"] {
            assert_eq!(validate_app(bad), Err(NameError::AppFormat), "{bad}");
        }
        for r in ["mix", "logger", "stdlib", "server", "phx_new", "path"] {
            assert!(
                matches!(validate_app(r), Err(NameError::AppReserved(_))),
                "{r}"
            );
        }
    }

    #[test]
    fn module_names_follow_the_generators() {
        assert_eq!(validate_module("MyApp", false), Ok(()));
        assert_eq!(validate_module("Acme.Shop_2", true), Ok(()));
        for bad in ["myApp", "My-App", "My.app", "My..App", ".My", "My."] {
            assert_eq!(
                validate_module(bad, false),
                Err(NameError::ModuleFormat),
                "{bad}"
            );
        }
        assert_eq!(
            validate_module("Base", false),
            Err(NameError::ModuleTaken("Base".into()))
        );
        // `mix new` checks the whole name only; `phx.new` every prefix.
        assert_eq!(validate_module("Enum.Shop", false), Ok(()));
        assert!(validate_module("Enum.Shop", true).is_err());
    }

    #[test]
    fn camelize_and_underscore_match_macro() {
        assert_eq!(camelize("my_app"), "MyApp");
        assert_eq!(camelize("app2_x"), "App2X");
        assert_eq!(camelize("a__b"), "AB");
        assert_eq!(underscore("MyApp"), "my_app");
        assert_eq!(underscore("Foo.BarBaz"), "foo/bar_baz");
        assert_eq!(underscore("HTTPClient"), "http_client");
        assert_eq!(underscore("App2X"), "app2_x");
    }
}
