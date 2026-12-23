//! Untrusted folders (C-09b; ADR 0811): git itself is not project code, but a repository's
//! own config can name programs git runs (hooks, `core.fsmonitor`, filter and merge
//! drivers, `gpg.program`, `core.sshCommand`, credential helpers). A downloaded project
//! carries its `.git/config`, so in a folder without a `TrustedProject` every command
//! gets `-c` overrides that come after every config file:
//!
//! - always: `core.hooksPath` = an empty folder, `core.fsmonitor=false`,
//!   `protocol.ext.allow=never`, `submodule.recurse=false`,
//!   `fetch.recurseSubmodules=false`, `push.recurseSubmodules=no`;
//! - for each program-valued key the repository (`local`, `worktree` scope, includes
//!   from them too) sets: the user's own value from another scope, or git's default, or an
//!   empty value where git reads empty as "none" (filter and merge drivers, `askPass`);
//!   credential helpers are reset and the user's own re-added;
//! - a key with no safe value (`core.gitProxy`, `gpg.ssh.defaultKeyCommand`,
//!   `core.alternateRefsCommand` set by the repository only) refuses the command with
//!   [`ErrorKind::Untrusted`]. (`core.worktree` is a path, not a program, and submodules set
//!   it; the working tree commands run in is the one discovery resolved from it.)
//!
//! Diff drivers (`diff.<name>.textconv`, `.command`, `diff.external`) need no override:
//! every diff this crate asks for passes `--no-textconv --no-ext-diff`, and the
//! terminal's commands (fetch, pull, push) don't run them.

use std::ffi::OsString;
use std::path::Path;

use crate::repo::{ErrorKind, GitError};

/// Where a config entry came from (`git config --show-scope`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The installation's or the system's.
    System,
    /// The user's (`~/.gitconfig`, `GIT_CONFIG_GLOBAL`).
    Global,
    /// The repository's `config` (and files it includes).
    Local,
    /// The working tree's `config.worktree`.
    Worktree,
    /// `-c` and `GIT_CONFIG_*` in the IDE's environment.
    Command,
    /// Anything else git reports.
    Other,
}

impl Scope {
    /// The repository's own: it travels with a downloaded project.
    pub fn is_project(self) -> bool {
        matches!(self, Scope::Local | Scope::Worktree)
    }
}

/// One entry of `git config --list --show-scope -z`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigEntry {
    /// Its scope.
    pub scope: Scope,
    /// The key as git prints it: section and name lower case, subsection as written.
    pub key: String,
    /// `None` for a key with no `=` (boolean true).
    pub value: Option<String>,
}

/// Parses `scope NUL key [LF value] NUL …`.
pub fn parse_config_list(out: &[u8]) -> Vec<ConfigEntry> {
    let mut v = Vec::new();
    let mut parts = out.split(|&b| b == 0);
    while let Some(scope) = parts.next() {
        if scope.is_empty() {
            continue;
        }
        let Some(kv) = parts.next() else { break };
        let scope = match scope {
            b"system" => Scope::System,
            b"global" => Scope::Global,
            b"local" => Scope::Local,
            b"worktree" => Scope::Worktree,
            b"command" => Scope::Command,
            _ => Scope::Other,
        };
        let kv = String::from_utf8_lossy(kv);
        let (key, value) = match kv.split_once('\n') {
            Some((k, v)) => (k.to_owned(), Some(v.to_owned())),
            None => (kv.into_owned(), None),
        };
        v.push(ConfigEntry { scope, key, value });
    }
    v
}

/// The overrides for one command.
#[derive(Debug, Default)]
pub struct Overrides {
    /// `-c key=value` pairs, in order.
    pub args: Vec<OsString>,
    /// Environment variables (editors, which env sets above config).
    pub env: Vec<(OsString, OsString)>,
    /// The repository's keys that were overridden (for the log and tests).
    pub neutralised: Vec<String>,
}

impl Overrides {
    fn set(&mut self, key: &str, value: &str) {
        let mut a = String::with_capacity(key.len() + value.len() + 1);
        a.push_str(key);
        a.push('=');
        a.push_str(value);
        self.args.push(OsString::from("-c"));
        self.args.push(OsString::from(a));
    }
}

/// Splits `section.sub.name` into (section, subsection, name).
fn split_key(key: &str) -> (&str, Option<&str>, &str) {
    let Some(first) = key.find('.') else {
        return (key, None, "");
    };
    let last = key.rfind('.').unwrap_or(first);
    if last == first {
        (&key[..first], None, &key[first + 1..])
    } else {
        (&key[..first], Some(&key[first + 1..last]), &key[last + 1..])
    }
}

/// The last value of `key` from a scope that is not the repository's (git: last wins).
fn user_value<'a>(entries: &'a [ConfigEntry], key: &str) -> Option<&'a str> {
    entries
        .iter()
        .rev()
        .find(|e| !e.scope.is_project() && e.key.eq_ignore_ascii_case(key))
        .map(|e| e.value.as_deref().unwrap_or(""))
}

/// The overrides for `entries` (the repository's whole config view). `terminal`: the
/// command runs in a terminal, where an editor may open (`git pull` merging).
pub fn overrides(
    entries: &[ConfigEntry],
    no_hooks: &Path,
    terminal: bool,
) -> Result<Overrides, GitError> {
    let mut o = Overrides::default();
    o.set("core.hooksPath", &no_hooks.to_string_lossy());
    o.set("core.fsmonitor", "false");
    o.set("protocol.ext.allow", "never");
    o.set("submodule.recurse", "false");
    o.set("fetch.recurseSubmodules", "false");
    o.set("push.recurseSubmodules", "no");
    // Each key the repository sets, once, in first-seen order.
    let mut seen: Vec<String> = Vec::new();
    for e in entries.iter().filter(|e| e.scope.is_project()) {
        let (section, sub, name) = split_key(&e.key);
        let section = section.to_ascii_lowercase();
        let name = name.to_ascii_lowercase();
        // A filter driver's four keys are overridden together, once.
        let group = if section == "filter" {
            let mut g = String::from("filter.");
            g.push_str(sub.unwrap_or(""));
            g
        } else {
            e.key.to_ascii_lowercase()
        };
        if seen.contains(&group) {
            continue;
        }
        seen.push(group);
        let mut hit = true;
        match (section.as_str(), sub, name.as_str()) {
            ("filter", Some(s), "clean" | "smudge" | "process" | "required") => {
                let mut base = String::from("filter.");
                base.push_str(s);
                let key = |n: &str| {
                    let mut k = base.clone();
                    k.push('.');
                    k.push_str(n);
                    k
                };
                // git reads an empty command as "no filter" (and `required` would then fail).
                o.set(&key("clean"), "");
                o.set(&key("smudge"), "");
                o.set(&key("process"), "");
                o.set(&key("required"), "false");
            }
            ("merge", Some(s), "driver") => {
                // An empty driver falls back to git's text merge.
                let mut k = String::from("merge.");
                k.push_str(s);
                k.push_str(".driver");
                o.set(&k, "");
            }
            ("gpg", None, "program") | ("gpg", Some("openpgp"), "program") => {
                o.set(&e.key, user_value(entries, &e.key).unwrap_or("gpg"));
            }
            ("gpg", Some("x509"), "program") => {
                o.set(&e.key, user_value(entries, &e.key).unwrap_or("gpgsm"));
            }
            ("gpg", Some("ssh"), "program") => {
                o.set(&e.key, user_value(entries, &e.key).unwrap_or("ssh-keygen"));
            }
            ("core", None, "sshcommand") => {
                o.set(&e.key, user_value(entries, &e.key).unwrap_or("ssh"));
            }
            ("core", None, "askpass") => {
                o.set(&e.key, user_value(entries, &e.key).unwrap_or(""));
            }
            ("remote", Some(_), "uploadpack") => {
                o.set(
                    &e.key,
                    user_value(entries, &e.key).unwrap_or("git-upload-pack"),
                );
            }
            ("remote", Some(_), "receivepack") => {
                o.set(
                    &e.key,
                    user_value(entries, &e.key).unwrap_or("git-receive-pack"),
                );
            }
            ("credential", _, "helper") => {
                // An empty value resets the helper list; then the user's own come back.
                o.set(&e.key, "");
                for u in entries
                    .iter()
                    .filter(|u| !u.scope.is_project() && u.key.eq_ignore_ascii_case(&e.key))
                {
                    o.set(&e.key, u.value.as_deref().unwrap_or(""));
                }
            }
            ("core", None, "editor") | ("sequence", None, "editor") => {
                let var = if section == "core" {
                    "GIT_EDITOR"
                } else {
                    "GIT_SEQUENCE_EDITOR"
                };
                if !terminal {
                    // Pipe commands already run with `:` (no editor).
                } else if let Some(v) = user_value(entries, &e.key) {
                    o.env.push((OsString::from(var), OsString::from(v)));
                } else {
                    let ed = std::env::var_os("VISUAL")
                        .or_else(|| std::env::var_os("EDITOR"))
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| OsString::from("vi"));
                    o.env.push((OsString::from(var), ed));
                }
            }
            ("core", None, "gitproxy" | "alternaterefscommand")
            | ("gpg", Some("ssh"), "defaultkeycommand") => {
                if user_value(entries, &e.key).is_none() {
                    let mut m =
                        String::from("This folder is not trusted, and its own git config sets ");
                    m.push_str(&e.key);
                    m.push_str(
                        ", which Iridis cannot switch off safely. Trust the folder to run \
                         git here, or use the terminal.",
                    );
                    return Err(GitError::with_kind(ErrorKind::Untrusted, m));
                }
                o.set(&e.key, user_value(entries, &e.key).unwrap_or(""));
            }
            _ => hit = false,
        }
        if hit {
            o.neutralised.push(e.key.clone());
        }
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(scope: Scope, key: &str, value: &str) -> ConfigEntry {
        ConfigEntry {
            scope,
            key: key.to_owned(),
            value: Some(value.to_owned()),
        }
    }

    fn args(o: &Overrides) -> Vec<String> {
        o.args
            .chunks(2)
            .map(|c| c[1].to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn parses_scopes_keys_and_values() {
        let out = b"local\0core.bare\nfalse\0global\0user.name\nIridis Test\0command\0x.flag\0local\0filter.LFS.clean\ngit-lfs clean -- %f\0";
        let e = parse_config_list(out);
        assert_eq!(e.len(), 4);
        assert_eq!(e[1], entry(Scope::Global, "user.name", "Iridis Test"));
        assert_eq!(e[2].value, None);
        assert_eq!(e[3].key, "filter.LFS.clean");
        assert_eq!(
            split_key("filter.LFS.clean"),
            ("filter", Some("LFS"), "clean")
        );
        assert_eq!(
            split_key("credential.https://x.example/a.b.helper"),
            ("credential", Some("https://x.example/a.b"), "helper")
        );
        assert_eq!(split_key("core.editor"), ("core", None, "editor"));
    }

    #[test]
    fn repository_programs_are_overridden_and_the_users_kept() {
        let entries = vec![
            entry(Scope::Global, "gpg.program", "/usr/bin/gpg2"),
            entry(Scope::Global, "credential.helper", "osxkeychain"),
            entry(Scope::Local, "gpg.program", "./evil"),
            entry(Scope::Local, "gpg.ssh.program", "./evil"),
            entry(Scope::Local, "filter.lfs.clean", "./evil"),
            entry(Scope::Local, "filter.lfs.smudge", "./evil"),
            entry(Scope::Local, "credential.helper", "./steal"),
            entry(Scope::Local, "core.sshCommand", "./evil"),
            entry(Scope::Worktree, "merge.ours.driver", "./evil"),
            entry(Scope::Local, "user.name", "Someone"),
        ];
        let o = overrides(&entries, Path::new("/x/no-hooks"), false).unwrap();
        let a = args(&o);
        assert_eq!(a[0], "core.hooksPath=/x/no-hooks");
        for want in [
            "core.fsmonitor=false",
            "gpg.program=/usr/bin/gpg2",
            "gpg.ssh.program=ssh-keygen",
            "filter.lfs.clean=",
            "filter.lfs.smudge=",
            "filter.lfs.process=",
            "filter.lfs.required=false",
            "core.sshCommand=ssh",
            "merge.ours.driver=",
        ] {
            assert!(a.iter().any(|x| x == want), "{want} missing from {a:?}");
        }
        // The helper list is reset, then the user's helper comes back.
        let i = a.iter().position(|x| x == "credential.helper=").unwrap();
        assert_eq!(a[i + 1], "credential.helper=osxkeychain");
        // The filter's four overrides are emitted once for its two keys.
        assert_eq!(a.iter().filter(|x| *x == "filter.lfs.clean=").count(), 1);
        assert!(!a.iter().any(|x| x.starts_with("user.name")));
        assert!(o.neutralised.contains(&"core.sshCommand".to_owned()));
    }

    #[test]
    fn keys_without_a_safe_value_refuse() {
        let entries = vec![entry(Scope::Local, "core.alternateRefsCommand", "./evil")];
        let e = overrides(&entries, Path::new("/x"), false).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Untrusted);
        // The user's own value is fine.
        let entries = vec![
            entry(Scope::Global, "core.gitProxy", "proxy"),
            entry(Scope::Local, "core.gitProxy", "./evil"),
        ];
        let o = overrides(&entries, Path::new("/x"), false).unwrap();
        assert!(args(&o).contains(&"core.gitProxy=proxy".to_owned()));
    }

    #[test]
    fn editors_go_through_the_environment_in_a_terminal() {
        let entries = vec![entry(Scope::Local, "core.editor", "./evil")];
        let pipe = overrides(&entries, Path::new("/x"), false).unwrap();
        assert!(pipe.env.is_empty());
        let term = overrides(&entries, Path::new("/x"), true).unwrap();
        assert_eq!(term.env.len(), 1);
        assert_eq!(term.env[0].0, "GIT_EDITOR");
        assert_ne!(term.env[0].1, "./evil");
    }
}
