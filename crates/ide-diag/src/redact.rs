//! Redaction of text before it goes into a diagnostics bundle (ADR 0632).
//!
//! Every text file in the bundle passes through one [`Redactor`]. In order:
//!
//! 1. **Secrets** become `<redacted>`:
//!    - PEM private-key blocks;
//!    - well-known token formats (GitHub, GitLab, AWS access keys, Slack, Stripe, Google
//!      API keys, `sk-` API keys, npm, Hex `HEX_API_KEY` values, JWTs);
//!    - `Authorization:` header values;
//!    - credentials in URLs (`https://user:pass@host`) and secret query parameters;
//!    - the value of any `key = value`, `key: value` or `"key": "value"` whose key names a
//!      secret (`password`, `secret`, `token`, `api_key`, `private_key`, `access_key`,
//!      `credential`, `cookie`, `salt`, `auth`, as a whole word or a `_`, `-` or `.`
//!      part, so `secret_key_base` and `HEX_API_KEY` match and `max_tokens` does not);
//!    - the Erlang distribution cookie (`-setcookie X`, `--cookie X`).
//! 2. **E-mail addresses** become `<email>`.
//! 3. **Paths:**
//!    - each open project's root becomes `<project>`;
//!    - the home directory becomes `~`;
//!    - any other user's home (`/home/x`, `/Users/x`, `C:\Users\x`) becomes `/home/<user>`.
//!
//!    Paths match with either slash, case-insensitively on Windows and macOS.
//! 4. **Names:** the user name and the host name, as whole words, become `<user>` and
//!    `<host>`. Names shorter than three characters and generic ones (`root`, `admin`,
//!    `runner` …) are left alone: they would mangle ordinary words.
//!
//! What is *not* redacted (and why) is listed in the ADR. In short: IP addresses and ports
//! (loopback ones are what Iridis logs, and they help), module names, versions, timings.
//!
//! Patterns compile once per [`Redactor`] (about 3 ms). A redactor is built off the UI
//! thread for each export; 4 MiB of log text takes 35–45 ms (release, ADR 0632).

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use regex::{Captures, Regex};

/// Placeholder for a secret value.
pub const SECRET: &str = "<redacted>";
/// Placeholder for an e-mail address.
pub const EMAIL: &str = "<email>";
/// Placeholder for an open project's root.
pub const PROJECT: &str = "<project>";
/// Placeholder for a user name.
pub const USER: &str = "<user>";
/// Placeholder for the host name.
pub const HOST: &str = "<host>";

/// User and host names that are ordinary words: never replaced on their own.
const GENERIC_NAMES: &[&str] = &[
    "root",
    "admin",
    "administrator",
    "user",
    "users",
    "guest",
    "test",
    "dev",
    "developer",
    "build",
    "runner",
    "ubuntu",
    "debian",
    "fedora",
    "vagrant",
    "docker",
    "localhost",
    "local",
    "default",
    "public",
    "shared",
    "iridis",
    "elixir",
    "erlang",
    "mix",
    // Path words: a fallback name taken from an odd home directory must not eat paths.
    "home",
    "tmp",
    "temp",
    "var",
    "usr",
    "opt",
    "src",
    "lib",
    "bin",
    "etc",
    "mnt",
    "srv",
    "work",
    "workspace",
    "app",
    "data",
];

/// What the redactor knows about this machine: the names and paths to hide.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    /// The home directory.
    pub home: Option<PathBuf>,
    /// The login name.
    pub user: Option<String>,
    /// The host name (a domain suffix is dropped too).
    pub host: Option<String>,
    /// Open project roots.
    pub projects: Vec<PathBuf>,
}

impl Scope {
    /// This machine's home, user and host, and the given project roots.
    pub fn current(projects: &[PathBuf]) -> Scope {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let home = env("HOME")
            .or_else(|| env("USERPROFILE"))
            .map(PathBuf::from);
        let user = env("USER")
            .or_else(|| env("LOGNAME"))
            .or_else(|| env("USERNAME"))
            .or_else(|| home.as_deref().and_then(home_owner));
        let mut projects = projects.to_vec();
        // The canonical form too: logs may print either.
        for p in projects.clone() {
            if let Ok(c) = std::fs::canonicalize(&p)
                && !projects.contains(&c)
            {
                projects.push(c);
            }
        }
        Scope {
            home,
            user,
            host: crate::system::host_name(),
            projects,
        }
    }
}

/// The account name in a home directory such as `/home/jdoe`, `/Users/jdoe` or
/// `C:\Users\jdoe`; `None` for other homes (`/tmp/home`, `/root`), whose last part is not
/// a name.
fn home_owner(home: &Path) -> Option<String> {
    let parent = home.parent()?.file_name()?.to_string_lossy();
    if !(parent.eq_ignore_ascii_case("home") || parent.eq_ignore_ascii_case("users")) {
        return None;
    }
    Some(home.file_name()?.to_string_lossy().into_owned())
}

/// How much of each kind a redaction replaced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Secret values.
    pub secrets: usize,
    /// E-mail addresses.
    pub emails: usize,
    /// Project roots, home directories and other users' homes.
    pub paths: usize,
    /// User and host names.
    pub names: usize,
}

impl Counts {
    /// Everything replaced.
    pub fn total(&self) -> usize {
        self.secrets + self.emails + self.paths + self.names
    }

    /// Adds `other`.
    pub fn add(&mut self, other: Counts) {
        self.secrets += other.secrets;
        self.emails += other.emails;
        self.paths += other.paths;
        self.names += other.names;
    }

    /// A short summary ("2 secrets, 14 paths"), or "nothing redacted".
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (n, one, many) in [
            (self.secrets, "secret", "secrets"),
            (self.emails, "e-mail address", "e-mail addresses"),
            (self.paths, "path", "paths"),
            (self.names, "name", "names"),
        ] {
            if n > 0 {
                parts.push(format!("{n} {}", if n == 1 { one } else { many }));
            }
        }
        if parts.is_empty() {
            "nothing redacted".to_owned()
        } else {
            format!("{} redacted", parts.join(", "))
        }
    }
}

/// A redacted text and what was replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redacted {
    /// The text with every match replaced.
    pub text: String,
    /// What was replaced.
    pub counts: Counts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Secret,
    Email,
    Path,
    Name,
}

/// How a rule rewrites a match.
#[derive(Debug)]
enum Rewrite {
    /// Replace the whole match.
    Whole(&'static str),
    /// Keep group 1, then the placeholder.
    KeepPrefix(&'static str),
    /// Keep group 1, the placeholder, then group 2 (the character after a path).
    Around(&'static str),
    /// Another user's home: keep the prefix, replace the name unless it is generic.
    OtherHome,
}

#[derive(Debug)]
struct Rule {
    kind: Kind,
    re: Regex,
    rewrite: Rewrite,
}

/// Secret key names: a whole word, or one `_`/`-`/`.`-separated part of a longer key.
const SECRET_KEY: &str = r"(?:password|passwd|passphrase|pwd|secret|token|api_?key|apikey|private_?key|access_?key|credentials?|cookie|salt|auth|bearer)";

/// The redaction rules for one export. See the module documentation.
#[derive(Debug)]
pub struct Redactor {
    rules: Vec<Rule>,
}

impl Redactor {
    /// Compiles the rules for `scope`.
    pub fn new(scope: &Scope) -> Redactor {
        let mut rules = Vec::new();
        let mut add = |kind, pattern: &str, rewrite| {
            // The patterns below are fixed or escaped; one that does not compile is a bug
            // caught by the tests, and is skipped rather than failing an export.
            if let Ok(re) = Regex::new(pattern) {
                rules.push(Rule { kind, re, rewrite });
            }
        };
        use Kind::*;
        use Rewrite::*;
        // 1. Secrets.
        add(
            Secret,
            r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
            Whole(SECRET),
        );
        add(
            Secret,
            concat!(
                r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}",
                r"|glpat-[A-Za-z0-9_\-]{20,}|(?:AKIA|ASIA)[0-9A-Z]{16}",
                r"|xox[abposr]-[A-Za-z0-9\-]{10,}|[sr]k_(?:live|test)_[A-Za-z0-9]{16,}",
                r"|AIza[0-9A-Za-z_\-]{35}|sk-[A-Za-z0-9_\-]{20,}|npm_[A-Za-z0-9]{36}",
                r"|eyJ[A-Za-z0-9_\-]{8,}\.eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,})"
            ),
            Whole(SECRET),
        );
        add(
            Secret,
            r"(?i)(\b(?:proxy-)?authorization\b\s*[:=]\s*(?:(?:bearer|basic|token|digest)\s+)?)[^\s,;]+",
            KeepPrefix(SECRET),
        );
        add(
            Secret,
            r"(?i)(\b[a-z][a-z0-9+.\-]*://)[^/\s:@]+:[^/\s@]+@",
            KeepPrefix("<redacted>@"),
        );
        add(
            Secret,
            &format!(r"(?i)([?&][A-Za-z0-9_.\-]*{SECRET_KEY}[A-Za-z0-9_.\-]*=)[^&\s#]+"),
            KeepPrefix(SECRET),
        );
        add(
            Secret,
            r"(-setcookie\s+|--cookie[\s=]+)[^\s]+",
            KeepPrefix(SECRET),
        );
        add(
            Secret,
            &format!(
                r#"(?i)(\b(?:[A-Za-z0-9]+[_.\-])*{SECRET_KEY}(?:[_.\-][A-Za-z0-9]+)*\b["']?\s*(?:=>|=|:)\s*)("[^"\n]*"|'[^'\n]*'|[^\s,;}}&)\]]+)"#
            ),
            KeepPrefix(SECRET),
        );
        // 2. E-mail addresses.
        add(
            Email,
            r"\b[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}\b",
            Whole(EMAIL),
        );
        // 3. Paths: projects (longest first), home, other users' homes.
        let case_insensitive = cfg!(any(windows, target_os = "macos"));
        let mut projects: Vec<&PathBuf> = scope.projects.iter().collect();
        projects.sort_by_key(|p| std::cmp::Reverse(p.as_os_str().len()));
        for p in projects {
            if let Some(re) = path_pattern(p, case_insensitive) {
                add(Path, &re, Around(PROJECT));
            }
        }
        if let Some(h) = &scope.home
            && let Some(re) = path_pattern(h, case_insensitive)
        {
            add(Path, &re, Around("~"));
        }
        add(
            Path,
            r#"(?i)((?:/home/|/Users/|\b[A-Z]:[\\/]+Users[\\/]+))([^/\\\s"'<>:]+)"#,
            OtherHome,
        );
        // 4. Names: the host first, as it often contains the user name (`jdoe-laptop`).
        if let Some(h) = scope.host.as_deref() {
            let short = h.split('.').next().unwrap_or(h);
            for n in [h, short] {
                if usable_name(n) {
                    add(Name, &word_pattern(n), Whole(HOST));
                }
                if n == short {
                    break;
                }
            }
        }
        if let Some(u) = scope.user.as_deref().filter(|u| usable_name(u)) {
            add(Name, &word_pattern(u), Whole(USER));
        }
        Redactor { rules }
    }

    /// Redacts `text`.
    pub fn redact(&self, text: &str) -> Redacted {
        let mut counts = Counts::default();
        let mut cur: Cow<'_, str> = Cow::Borrowed(text);
        for rule in &self.rules {
            let mut n = 0usize;
            let out = rule.re.replace_all(&cur, |c: &Captures<'_>| {
                let (s, counted) = rewrite(&rule.rewrite, c);
                if counted {
                    n += 1;
                }
                s
            });
            if let Cow::Owned(s) = out {
                cur = Cow::Owned(s);
            }
            match rule.kind {
                Kind::Secret => counts.secrets += n,
                Kind::Email => counts.emails += n,
                Kind::Path => counts.paths += n,
                Kind::Name => counts.names += n,
            }
        }
        Redacted {
            text: cur.into_owned(),
            counts,
        }
    }
}

/// The replacement for one match, and whether it counts (a generic home name does not).
fn rewrite(r: &Rewrite, c: &Captures<'_>) -> (String, bool) {
    let g = |i: usize| c.get(i).map_or("", |m| m.as_str());
    match r {
        Rewrite::Whole(p) => ((*p).to_owned(), true),
        Rewrite::KeepPrefix(p) => (format!("{}{p}", g(1)), true),
        Rewrite::Around(p) => (format!("{p}{}", g(1)), true),
        Rewrite::OtherHome => {
            let name = g(2);
            let generic = name.starts_with('<')
                || GENERIC_NAMES.iter().any(|n| n.eq_ignore_ascii_case(name))
                || name.eq_ignore_ascii_case("all users");
            if generic {
                (g(0).to_owned(), false)
            } else {
                (format!("{}{USER}", g(1)), true)
            }
        }
    }
}

/// A name long and specific enough to replace as a word.
fn usable_name(n: &str) -> bool {
    n.chars().count() >= 3 && !GENERIC_NAMES.iter().any(|g| g.eq_ignore_ascii_case(n))
}

fn word_pattern(n: &str) -> String {
    format!(r"\b{}\b", regex::escape(n))
}

/// `path` as a pattern: either slash between components, a trailing slash optional, and
/// group 1 the character after it (or the end), so `/home/al` does not match `/home/alice`.
fn path_pattern(path: &Path, case_insensitive: bool) -> Option<String> {
    let s = path.to_str()?.trim_end_matches(['/', '\\']);
    let parts: Vec<String> = s.split(['/', '\\']).map(regex::escape).collect::<Vec<_>>();
    // A root or a one-component path ("/", "C:") would match far too much.
    if parts.iter().filter(|p| !p.is_empty()).count() < 2 {
        return None;
    }
    let body = parts.join(r"[\\/]");
    Some(format!(
        "{}{body}([^A-Za-z0-9._\\-]|$)",
        if case_insensitive { "(?i)" } else { "" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope {
            home: Some(PathBuf::from("/home/jdoe")),
            user: Some("jdoe".into()),
            host: Some("jdoe-laptop.example.lan".into()),
            projects: vec![PathBuf::from("/home/jdoe/work/acme_billing")],
        }
    }

    fn r(text: &str) -> Redacted {
        Redactor::new(&scope()).redact(text)
    }

    #[test]
    fn secrets_in_known_formats() {
        for (input, want) in [
            (
                "token ghp_abcdefghijklmnopqrstuvwxyz0123456789 used",
                "token <redacted> used",
            ),
            ("glpat-abcdefghijklmnopqrstu end", "<redacted> end"),
            ("key AKIAIOSFODNN7EXAMPLE.", "key <redacted>."),
            (
                "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
                "jwt <redacted>",
            ),
            (
                "Authorization: Bearer abc.def-123",
                "Authorization: Bearer <redacted>",
            ),
            (
                "git clone https://jdoe:hunter2@git.example.com/x.git",
                "git clone https://<redacted>@git.example.com/x.git",
            ),
            (
                "GET /callback?code=1&access_token=xyz123&x=2",
                "GET /callback?code=1&access_token=<redacted>&x=2",
            ),
            (
                "erl -sname a -setcookie s3cr3t -noshell",
                "erl -sname a -setcookie <redacted> -noshell",
            ),
        ] {
            assert_eq!(r(input).text, want, "{input}");
        }
    }

    #[test]
    fn secret_keys_and_their_values() {
        for (input, want) in [
            ("SECRET_KEY_BASE=abc123def", "SECRET_KEY_BASE=<redacted>"),
            ("HEX_API_KEY=0123456789abcdef", "HEX_API_KEY=<redacted>"),
            ("password: \"hunter 2\"", "password: <redacted>"),
            (
                r#"{"api_key": "k-1", "n": 1}"#,
                r#"{"api_key": <redacted>, "n": 1}"#,
            ),
            ("signing_salt: 'xyz'", "signing_salt: <redacted>"),
            ("db.password=pw rest", "db.password=<redacted> rest"),
            ("auth => \"x\"", "auth => <redacted>"),
        ] {
            assert_eq!(r(input).text, want, "{input}");
        }
        // Not secrets: a key that merely contains the letters, prose, and counts.
        for keep in [
            "max_tokens=5",
            "author: Jane",
            "tokenizer: fast",
            "the token was refused",
            "authentic = true",
        ] {
            assert_eq!(r(keep).text, keep, "{keep}");
        }
    }

    #[test]
    fn pem_private_keys() {
        let t = "a\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\nBBBB\n-----END OPENSSH PRIVATE KEY-----\nb";
        let out = r(t);
        assert_eq!(out.text, "a\n<redacted>\nb");
        assert_eq!(out.counts.secrets, 1);
        // A public certificate stays.
        let cert = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----";
        assert_eq!(r(cert).text, cert);
    }

    #[test]
    fn emails() {
        let out = r("contact jane.doe+x@mail.example.org, or a@b.co.");
        assert_eq!(out.text, "contact <email>, or <email>.");
        assert_eq!(out.counts.emails, 2);
        // Versions and node names without a domain are not addresses.
        assert_eq!(r("phoenix@1.7.14").text, "phoenix@1.7.14");
    }

    #[test]
    fn project_home_and_other_homes() {
        let out = r(
            "open /home/jdoe/work/acme_billing/lib/a.ex; elixir at /home/jdoe/.local/bin; other /home/alice/x; /home/jdoe2/y",
        );
        assert_eq!(
            out.text,
            "open <project>/lib/a.ex; elixir at ~/.local/bin; other /home/<user>/x; /home/<user>/y"
        );
        assert_eq!(out.counts.paths, 4);
        // The project root itself, at the end of a line and in quotes.
        assert_eq!(
            r("root \"/home/jdoe/work/acme_billing\"\n/home/jdoe/work/acme_billing").text,
            "root \"<project>\"\n<project>"
        );
        // A sibling whose name starts like the project is still under home.
        assert_eq!(
            r("/home/jdoe/work/acme_billing_old/x").text,
            "~/work/acme_billing_old/x"
        );
        // Generic homes stay.
        assert_eq!(r("/Users/Shared/x").text, "/Users/Shared/x");
    }

    #[test]
    fn windows_paths_either_slash() {
        let s = Scope {
            home: Some(PathBuf::from(r"C:\Users\JDoe")),
            user: Some("JDoe".into()),
            host: None,
            projects: vec![PathBuf::from(r"C:\Users\JDoe\src\shop")],
        };
        let red = Redactor::new(&s);
        let out = red.redact(r"C:\Users\JDoe\src\shop\mix.exs and C:/Users/JDoe/AppData/x and C:\Users\Bob\y and C:\Users\Public\z");
        assert!(
            out.text.starts_with(r"<project>\mix.exs and "),
            "{}",
            out.text
        );
        assert!(out.text.contains("~/AppData/x"), "{}", out.text);
        assert!(out.text.contains(r"C:\Users\<user>\y"), "{}", out.text);
        assert!(out.text.contains(r"C:\Users\Public\z"), "{}", out.text);
    }

    #[test]
    fn user_and_host_names_as_words() {
        let out = r("node iridis_42@jdoe-laptop started by jdoe; jdoes and xjdoe stay");
        assert_eq!(
            out.text,
            "node iridis_42@<host> started by <user>; jdoes and xjdoe stay"
        );
        assert_eq!(out.counts.names, 2);
        // Generic or short names are never replaced on their own.
        let s = Scope {
            user: Some("dev".into()),
            host: Some("ab".into()),
            ..Scope::default()
        };
        assert_eq!(
            Redactor::new(&s).redact("dev build on ab").text,
            "dev build on ab"
        );
        // A path word as the name (a container's HOME=/tmp/home) leaves paths readable.
        let s = Scope {
            home: Some(PathBuf::from("/tmp/home")),
            user: Some("home".into()),
            ..Scope::default()
        };
        assert_eq!(
            Redactor::new(&s)
                .redact("/home/bob/.local/bin and /tmp/home/x")
                .text,
            "/home/<user>/.local/bin and ~/x"
        );
    }

    #[test]
    fn the_fallback_user_name_comes_only_from_a_real_home() {
        assert_eq!(home_owner(Path::new("/home/jdoe")).as_deref(), Some("jdoe"));
        assert_eq!(
            home_owner(Path::new("/Users/jdoe")).as_deref(),
            Some("jdoe")
        );
        assert_eq!(home_owner(Path::new("/tmp/home")), None);
        assert_eq!(home_owner(Path::new("/root")), None);
        if cfg!(windows) {
            assert_eq!(
                home_owner(Path::new(r"C:\Users\jdoe")).as_deref(),
                Some("jdoe")
            );
        }
    }

    #[test]
    fn counts_and_summary() {
        let out = r("password=x /home/jdoe/a jane@x.org jdoe-laptop");
        assert_eq!(
            out.counts,
            Counts {
                secrets: 1,
                emails: 1,
                paths: 1,
                names: 1
            }
        );
        assert_eq!(
            out.counts.summary(),
            "1 secret, 1 e-mail address, 1 path, 1 name redacted"
        );
        assert_eq!(Counts::default().summary(), "nothing redacted");
        // Text with nothing to redact comes back unchanged.
        let plain = "[  12.0ms INFO  iridis] Iridis 0.0.1 starting";
        assert_eq!(r(plain).text, plain);
    }

    #[test]
    fn seeded_canaries_never_survive() {
        // The F-03a redaction check seeds canaries like these into logs and settings.
        let canaries = [
            "IRIDIS_CANARY_SECRET=canary-7f3a9e",
            "token: canary-7f3a9e",
            "https://canary:canary-7f3a9e@hex.example",
            "ghp_CANARYcanaryCANARYcanary0000",
        ];
        for c in canaries {
            let out = r(c).text;
            assert!(!out.contains("canary-7f3a9e"), "{c} -> {out}");
            assert!(!out.contains("CANARYcanary"), "{c} -> {out}");
        }
    }
}
