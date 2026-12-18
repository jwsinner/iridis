//! Program resolution, command lines and environment blocks for our own `CreateProcessW`
//! (PTY spawns), plus resolution for std-based spawns.
//!
//! The quoting rules follow the Rust standard library's Windows implementation
//! (MIT/Apache-2.0), including its batch-file hardening (CVE-2024-24576).

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

use crate::spec::{CommandSpec, EnvOp};

/// Extensions tried, in order, for a program given without one.
const EXTS: &[&str] = &["exe", "com", "bat", "cmd"];

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// Resolves the spec's program to a path. A bare name is searched on the child's `PATH` (as
/// set by the spec, else the IDE's), never in the current directory, trying `.exe`, `.com`,
/// `.bat`, `.cmd` when it has no extension, so `mix` finds `mix.bat`.
pub(crate) fn resolve_program(spec: &CommandSpec) -> io::Result<PathBuf> {
    let prog = Path::new(&spec.program);
    if spec.program.is_empty() {
        return Err(invalid("empty program"));
    }
    let has_dir = spec
        .program
        .encode_wide()
        .any(|c| c == b'\\' as u16 || c == b'/' as u16 || c == b':' as u16);
    if has_dir {
        return Ok(with_extension_if_found(prog).unwrap_or_else(|| prog.to_owned()));
    }
    let path_var = child_env(spec, OsStr::new("PATH"));
    for dir in std::env::split_paths(path_var.as_deref().unwrap_or_default()) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if let Some(found) = with_extension_if_found(&dir.join(prog)) {
            return Ok(found);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "program not found on PATH",
    ))
}

fn with_extension_if_found(p: &Path) -> Option<PathBuf> {
    if p.extension().is_some() && p.is_file() {
        return Some(p.to_owned());
    }
    for ext in EXTS {
        let mut s = p.as_os_str().to_owned();
        s.push(".");
        s.push(ext);
        let cand = PathBuf::from(s);
        if cand.is_file() {
            return Some(cand);
        }
    }
    p.is_file().then(|| p.to_owned())
}

/// Value of `name` in the child's environment.
fn child_env(spec: &CommandSpec, name: &OsStr) -> Option<OsString> {
    let mut val = if spec.env_clear {
        None
    } else {
        std::env::var_os(name)
    };
    for op in &spec.env {
        match op {
            EnvOp::Set(k, v) if eq_ignore_case(k, name) => val = Some(v.clone()),
            EnvOp::Remove(k) if eq_ignore_case(k, name) => val = None,
            _ => {}
        }
    }
    val
}

fn upper(s: &OsStr) -> Vec<u16> {
    s.encode_wide()
        .map(|c| {
            if (b'a' as u16..=b'z' as u16).contains(&c) {
                c - 32
            } else {
                c
            }
        })
        .collect()
}

fn eq_ignore_case(a: &OsStr, b: &OsStr) -> bool {
    upper(a) == upper(b)
}

pub(crate) fn is_batch(p: &Path) -> bool {
    p.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"))
}

/// `%SystemRoot%\System32\cmd.exe`, from the system directory rather than `PATH`.
pub(crate) fn cmd_exe() -> io::Result<PathBuf> {
    system_file("cmd.exe")
}

/// `name` inside the system directory (`%SystemRoot%\System32`).
pub(crate) fn system_file(name: &str) -> io::Result<PathBuf> {
    let mut buf = [0u16; 512];
    // SAFETY: buffer and length describe `buf`.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&buf[..n])).join(name))
}

fn ensure_no_nuls(s: &OsStr) -> io::Result<()> {
    if s.encode_wide().any(|c| c == 0) {
        Err(invalid("argument contains NUL"))
    } else {
        Ok(())
    }
}

/// MSVCRT-style quoting of one argument.
fn append_arg(cmd: &mut Vec<u16>, arg: &OsStr, force_quote: bool) -> io::Result<()> {
    ensure_no_nuls(arg)?;
    let quote = force_quote
        || arg.is_empty()
        || arg
            .encode_wide()
            .any(|c| c == b' ' as u16 || c == b'\t' as u16);
    if quote {
        cmd.push(b'"' as u16);
    }
    let mut backslashes = 0usize;
    for x in arg.encode_wide() {
        if x == b'\\' as u16 {
            backslashes += 1;
        } else {
            if x == b'"' as u16 {
                // 2n+1 backslashes before an internal quote.
                cmd.extend(std::iter::repeat_n(b'\\' as u16, backslashes + 1));
            }
            backslashes = 0;
        }
        cmd.push(x);
    }
    if quote {
        // 2n backslashes before the closing quote.
        cmd.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
        cmd.push(b'"' as u16);
    }
    Ok(())
}

/// Quoting of one argument for `cmd.exe /c` running a batch file.
fn append_bat_arg(cmd: &mut Vec<u16>, arg: &OsStr) -> io::Result<()> {
    ensure_no_nuls(arg)?;
    if arg
        .encode_wide()
        .any(|c| c == b'\r' as u16 || c == b'\n' as u16)
    {
        return Err(invalid("batch file arguments may not contain line breaks"));
    }
    const UNQUOTED: &str = r"#$*+-./:?@\_";
    let mut quote = arg.is_empty() || arg.encode_wide().last() == Some(b'\\' as u16);
    for c in arg.to_string_lossy().chars() {
        let ascii_needs_quotes =
            c.is_ascii() && !(c.is_ascii_alphanumeric() || UNQUOTED.contains(c));
        if ascii_needs_quotes || c.is_control() {
            quote = true;
        }
    }
    if quote {
        cmd.push(b'"' as u16);
    }
    let mut backslashes = 0usize;
    for x in arg.encode_wide() {
        if x == b'\\' as u16 {
            backslashes += 1;
        } else {
            if x == b'"' as u16 {
                cmd.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
                cmd.push(b'"' as u16);
            } else if x == b'%' as u16 {
                // `%%cd:~,%` expands to nothing and stops `%VAR%` expansion.
                cmd.extend("%%cd:~,".encode_utf16());
            }
            backslashes = 0;
        }
        cmd.push(x);
    }
    if quote {
        cmd.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
        cmd.push(b'"' as u16);
    }
    Ok(())
}

/// Application name and NUL-terminated command line for `program` and `args`.
pub(crate) fn command_line(program: &Path, args: &[OsString]) -> io::Result<(PathBuf, Vec<u16>)> {
    if is_batch(program) {
        let script = program.as_os_str();
        if script.encode_wide().any(|c| c == b'"' as u16) {
            return Err(invalid("batch file path may not contain a quote"));
        }
        let mut cmd: Vec<u16> = "cmd.exe /e:ON /v:OFF /d /c \"\"".encode_utf16().collect();
        cmd.extend(script.encode_wide());
        cmd.push(b'"' as u16);
        for a in args {
            cmd.push(b' ' as u16);
            append_bat_arg(&mut cmd, a)?;
        }
        cmd.push(b'"' as u16);
        cmd.push(0);
        Ok((cmd_exe()?, cmd))
    } else {
        let mut cmd = Vec::new();
        // Always quote the program so the child parses its own name unambiguously.
        append_arg(&mut cmd, program.as_os_str(), true)?;
        for a in args {
            cmd.push(b' ' as u16);
            append_arg(&mut cmd, a, false)?;
        }
        cmd.push(0);
        Ok((program.to_owned(), cmd))
    }
}

/// Unicode environment block (`k=v\0...\0`) for the child, sorted case-insensitively.
pub(crate) fn env_block(spec: &CommandSpec) -> io::Result<Vec<u16>> {
    let mut vars: Vec<(OsString, OsString)> = if spec.env_clear {
        Vec::new()
    } else {
        std::env::vars_os().collect()
    };
    for op in &spec.env {
        let name = match op {
            EnvOp::Set(k, _) | EnvOp::Remove(k) => k,
        };
        if name.is_empty() || name.encode_wide().skip(1).any(|c| c == b'=' as u16) {
            return Err(invalid("invalid environment variable name"));
        }
        vars.retain(|(k, _)| !eq_ignore_case(k, name));
        if let EnvOp::Set(k, v) = op {
            ensure_no_nuls(v)?;
            vars.push((k.clone(), v.clone()));
        }
    }
    vars.sort_by_cached_key(|(k, _)| upper(k));
    let mut block = Vec::new();
    for (k, v) in &vars {
        block.extend(k.encode_wide());
        block.push(b'=' as u16);
        block.extend(v.encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// NUL-terminated wide string.
pub(crate) fn wide(s: &OsStr) -> io::Result<Vec<u16>> {
    ensure_no_nuls(s)?;
    Ok(s.encode_wide().chain(std::iter::once(0)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(args: &[&str]) -> String {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (_, l) = command_line(Path::new(r"C:\bin\tool.exe"), &args).unwrap();
        String::from_utf16_lossy(&l[..l.len() - 1])
    }

    #[test]
    fn quotes_like_msvcrt() {
        assert_eq!(
            line(&["a", "b c", "", r#"x"y"#, r"d\"]),
            r#""C:\bin\tool.exe" a "b c" "" x\"y d\"#
        );
        assert_eq!(line(&[r"e f\"]), r#""C:\bin\tool.exe" "e f\\""#);
    }

    #[test]
    fn batch_args_are_hardened() {
        let args: Vec<OsString> = ["-S", "mix", "a&b", "%PATH%"]
            .iter()
            .map(OsString::from)
            .collect();
        let (app, l) = command_line(Path::new(r"C:\elixir\bin\iex.bat"), &args).unwrap();
        assert!(app.ends_with("cmd.exe"));
        let s = String::from_utf16_lossy(&l[..l.len() - 1]);
        assert_eq!(
            s,
            r#"cmd.exe /e:ON /v:OFF /d /c ""C:\elixir\bin\iex.bat" -S mix "a&b" "%%cd:~,%PATH%%cd:~,%"""#
        );
        let bad = [OsString::from("a\nb")];
        assert!(command_line(Path::new(r"C:\x.bat"), &bad).is_err());
    }
}
