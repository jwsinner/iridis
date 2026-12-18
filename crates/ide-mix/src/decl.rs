//! Static toolchain declarations: `.tool-versions` (asdf, mise) and `mise.toml` and its
//! variants, read as data and never executed (spec MX-02, §9.2: safe for untrusted projects).
//!
//! Lookup follows the version managers' rules closely enough to say what a project declares;
//! for trusted projects the version manager itself is authoritative (see `resolve`).
//!
//! - Directories are searched from the project root up to the filesystem root; the nearest
//!   declaration of a tool wins. The user's global files (`~/.tool-versions`, mise's global
//!   `config.toml`) come last.
//! - Within one directory the order is mise's: `mise.local.toml`, `.mise.local.toml`,
//!   `mise.toml`, `.mise.toml`, `.mise/config.toml`, `mise/config.toml`,
//!   `.config/mise/config.toml`, `.config/mise.toml`, then `.tool-versions`.
//! - `MISE_<TOOL>_VERSION` and `ASDF_<TOOL>_VERSION` override files, as in both managers.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::env::HostEnv;

/// Declaration files bigger than this are ignored (a real one is a few hundred bytes).
const MAX_DECL_BYTES: u64 = 64 * 1024;

/// Files checked in each directory, highest precedence first.
const DIR_FILES: &[(&str, DeclFile)] = &[
    ("mise.local.toml", DeclFile::MiseToml),
    (".mise.local.toml", DeclFile::MiseToml),
    ("mise.toml", DeclFile::MiseToml),
    (".mise.toml", DeclFile::MiseToml),
    (".mise/config.toml", DeclFile::MiseToml),
    ("mise/config.toml", DeclFile::MiseToml),
    (".config/mise/config.toml", DeclFile::MiseToml),
    (".config/mise.toml", DeclFile::MiseToml),
    (".tool-versions", DeclFile::ToolVersions),
];

/// A tool a declaration can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolName {
    /// Elixir (`elixir`; also gives `mix` and `iex`).
    Elixir,
    /// Erlang/OTP (`erlang`; gives `erl`).
    Erlang,
}

impl ToolName {
    /// The name version managers use: `elixir`, `erlang`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Elixir => "elixir",
            Self::Erlang => "erlang",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        // Backend prefixes: `core:erlang`, `asdf:mise-plugins/mise-elixir`, `vfox:...`.
        let k = key.rsplit(':').next().unwrap_or(key);
        let k = k.rsplit('/').next().unwrap_or(k);
        let k = k
            .strip_prefix("asdf-")
            .or_else(|| k.strip_prefix("mise-"))
            .or_else(|| k.strip_prefix("vfox-"))
            .unwrap_or(k);
        match k {
            "elixir" => Some(Self::Elixir),
            "erlang" | "erl" | "otp" => Some(Self::Erlang),
            _ => None,
        }
    }
}

impl fmt::Display for ToolName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Kind of declaration source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclFile {
    /// `.tool-versions` (read by asdf and mise).
    ToolVersions,
    /// `mise.toml` or a variant (mise only).
    MiseToml,
    /// An environment variable such as `MISE_ELIXIR_VERSION` or `ASDF_ELIXIR_VERSION`.
    EnvVar,
}

/// One tool version declared by a file or variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// Which tool.
    pub tool: ToolName,
    /// The version as written: `1.19.7-otp-28`, `1.19`, `latest`, `system`, `path:/x`, `ref:v1`.
    pub spec: String,
    /// The declaring file, or the variable name for [`DeclFile::EnvVar`].
    pub source: PathBuf,
    /// Kind of source.
    pub kind: DeclFile,
}

/// A declaration file that could not be read as data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclError {
    /// The file.
    pub file: PathBuf,
    /// What was wrong.
    pub message: String,
}

/// What a project declares statically.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declarations {
    /// Effective Elixir declaration, if any.
    pub elixir: Option<Declaration>,
    /// Effective Erlang/OTP declaration, if any.
    pub erlang: Option<Declaration>,
    /// Every declaration file found, nearest first (including ones that declared neither
    /// tool), for the doctor.
    pub files: Vec<PathBuf>,
    /// Files that exist but could not be parsed.
    pub errors: Vec<DeclError>,
}

impl Declarations {
    /// The effective declaration for `tool`.
    pub fn get(&self, tool: ToolName) -> Option<&Declaration> {
        match tool {
            ToolName::Elixir => self.elixir.as_ref(),
            ToolName::Erlang => self.erlang.as_ref(),
        }
    }

    /// True if either tool is declared.
    pub fn any(&self) -> bool {
        self.elixir.is_some() || self.erlang.is_some()
    }

    fn offer(&mut self, d: Declaration) {
        let slot = match d.tool {
            ToolName::Elixir => &mut self.elixir,
            ToolName::Erlang => &mut self.erlang,
        };
        if slot.is_none() {
            *slot = Some(d);
        }
    }
}

/// Parses `.tool-versions`: `<tool> <version> [<fallback>...]` per line, `#` comments.
/// Returns `(tool, first version)` pairs in file order.
pub fn parse_tool_versions(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut words = line.split_whitespace();
        if let (Some(tool), Some(version)) = (words.next(), words.next()) {
            out.push((tool.to_owned(), version.to_owned()));
        }
    }
    out
}

/// Parses the `[tools]` table of a `mise.toml`: `elixir = "1.19"`,
/// `elixir = ["1.19", "1.18"]` (first wins) or `elixir = { version = "1.19" }`.
/// Returns `(tool, version)` pairs.
pub fn parse_mise_toml(text: &str) -> Result<Vec<(String, String)>, String> {
    let table: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| e.message().to_owned())?;
    let mut out = Vec::new();
    let Some(tools) = table.get("tools").and_then(|t| t.as_table()) else {
        return Ok(out);
    };
    for (k, v) in tools {
        let version = match v {
            toml::Value::String(s) => Some(s.clone()),
            toml::Value::Array(a) => a.first().and_then(|x| match x {
                toml::Value::String(s) => Some(s.clone()),
                toml::Value::Table(t) => {
                    t.get("version").and_then(|v| v.as_str()).map(str::to_owned)
                }
                _ => None,
            }),
            toml::Value::Table(t) => t.get("version").and_then(|v| v.as_str()).map(str::to_owned),
            _ => None,
        };
        if let Some(version) = version {
            out.push((k.clone(), version));
        }
    }
    Ok(out)
}

/// mise's global config file: `$MISE_GLOBAL_CONFIG_FILE`, else
/// `$MISE_CONFIG_DIR/config.toml`, else `$XDG_CONFIG_HOME/mise/config.toml`, else
/// `~/.config/mise/config.toml`.
pub fn mise_global_config(env: &HostEnv) -> Option<PathBuf> {
    if let Some(f) = env.abs_path("MISE_GLOBAL_CONFIG_FILE") {
        return Some(f);
    }
    if let Some(d) = env.abs_path("MISE_CONFIG_DIR") {
        return Some(d.join("config.toml"));
    }
    if let Some(d) = env.abs_path("XDG_CONFIG_HOME") {
        return Some(d.join("mise").join("config.toml"));
    }
    Some(env.home()?.join(".config").join("mise").join("config.toml"))
}

fn read_small(path: &Path) -> Option<std::io::Result<String>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    if meta.len() > MAX_DECL_BYTES {
        return Some(Err(std::io::Error::other(
            "file too large for a declaration",
        )));
    }
    Some(std::fs::read_to_string(path))
}

fn read_file(out: &mut Declarations, path: &Path, kind: DeclFile) {
    let Some(text) = read_small(path) else {
        return;
    };
    out.files.push(path.to_owned());
    let text = match text {
        Ok(t) => t,
        Err(e) => {
            out.errors.push(DeclError {
                file: path.to_owned(),
                message: e.to_string(),
            });
            return;
        }
    };
    let pairs = match kind {
        DeclFile::ToolVersions => parse_tool_versions(&text),
        DeclFile::MiseToml => match parse_mise_toml(&text) {
            Ok(p) => p,
            Err(message) => {
                out.errors.push(DeclError {
                    file: path.to_owned(),
                    message,
                });
                return;
            }
        },
        DeclFile::EnvVar => return,
    };
    for (key, spec) in pairs {
        if let Some(tool) = ToolName::from_key(&key) {
            out.offer(Declaration {
                tool,
                spec,
                source: path.to_owned(),
                kind,
            });
        }
    }
}

/// Reads every static declaration that applies to `project` (a directory; `None` for only
/// the environment and the user's global files). Reads files only; runs nothing. Cost: a few
/// `stat` calls per ancestor directory.
pub fn discover(project: Option<&Path>, env: &HostEnv) -> Declarations {
    let mut out = Declarations::default();
    for tool in [ToolName::Elixir, ToolName::Erlang] {
        let upper = tool.as_str().to_ascii_uppercase();
        for var in [
            format!("MISE_{upper}_VERSION"),
            format!("ASDF_{upper}_VERSION"),
        ] {
            if let Some(v) = env.non_empty(&var) {
                out.offer(Declaration {
                    tool,
                    spec: v.to_string_lossy().trim().to_owned(),
                    source: PathBuf::from(&var),
                    kind: DeclFile::EnvVar,
                });
                break;
            }
        }
    }
    let home = env.home();
    let mut seen_home = false;
    for dir in project.into_iter().flat_map(Path::ancestors) {
        seen_home |= home.as_deref() == Some(dir);
        for (name, kind) in DIR_FILES {
            read_file(&mut out, &dir.join(name), *kind);
        }
    }
    if let (Some(h), false) = (&home, seen_home) {
        read_file(&mut out, &h.join(".tool-versions"), DeclFile::ToolVersions);
    }
    if let Some(g) = mise_global_config(env)
        && !out.files.contains(&g)
    {
        read_file(&mut out, &g, DeclFile::MiseToml);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn tool_versions_syntax() {
        let t = "# comment\nerlang 28.5.0.10 27.3\n\nelixir   1.19.7-otp-28 # trailing\nnodejs\n";
        assert_eq!(
            parse_tool_versions(t),
            vec![
                ("erlang".into(), "28.5.0.10".into()),
                ("elixir".into(), "1.19.7-otp-28".into())
            ]
        );
    }

    #[test]
    fn mise_toml_syntax() {
        let t = r#"
[env]
FOO = "{{ exec(command='rm -rf /') }}"
[tools]
elixir = ["1.19", "1.18"]
"core:erlang" = { version = "28" }
node = "22"
"#;
        let mut p = parse_mise_toml(t).unwrap();
        p.sort();
        assert_eq!(
            p,
            vec![
                ("core:erlang".into(), "28".into()),
                ("elixir".into(), "1.19".into()),
                ("node".into(), "22".into())
            ]
        );
        assert!(parse_mise_toml("[tools\n").is_err());
        assert_eq!(parse_mise_toml("[env]\nA = 1\n").unwrap(), vec![]);
    }

    #[test]
    fn tool_keys() {
        assert_eq!(ToolName::from_key("elixir"), Some(ToolName::Elixir));
        assert_eq!(ToolName::from_key("core:erlang"), Some(ToolName::Erlang));
        assert_eq!(
            ToolName::from_key("asdf:mise-plugins/mise-elixir"),
            Some(ToolName::Elixir)
        );
        assert_eq!(
            ToolName::from_key("asdf:asdf-vm/asdf-erlang"),
            Some(ToolName::Erlang)
        );
        assert_eq!(ToolName::from_key("node"), None);
    }

    #[test]
    fn nearest_wins_and_mise_beats_tool_versions() {
        let t = TempDir::new("decl");
        let proj = t.mkdir("ws/proj/app");
        t.write("ws/.tool-versions", "elixir 1.18.4\nerlang 27.3\n");
        t.write("ws/proj/.tool-versions", "elixir 1.20.5-otp-29\n");
        t.write("ws/proj/mise.toml", "[tools]\nelixir = \"1.19\"\n");
        let env = HostEnv::from_vars([("HOME", t.path().join("home"))]);
        let d = discover(Some(&proj), &env);
        let ex = d.elixir.unwrap();
        assert_eq!((ex.spec.as_str(), ex.kind), ("1.19", DeclFile::MiseToml));
        assert_eq!(ex.source, t.path().join("ws/proj/mise.toml"));
        let erl = d.erlang.unwrap();
        assert_eq!(erl.spec, "27.3");
        assert_eq!(erl.source, t.path().join("ws/.tool-versions"));
        assert_eq!(d.files.len(), 3);
        assert!(d.errors.is_empty());
    }

    #[test]
    fn env_vars_override_and_errors_are_reported() {
        let t = TempDir::new("decl-env");
        let proj = t.mkdir("p");
        t.write("p/.mise.toml", "[tools\nbroken");
        t.write("home/.tool-versions", "erlang 28\n");
        let env = HostEnv::from_vars([
            ("HOME", t.path().join("home").into_os_string()),
            ("ASDF_ELIXIR_VERSION", "1.19.7".into()),
        ]);
        let d = discover(Some(&proj), &env);
        assert_eq!(d.elixir.as_ref().unwrap().kind, DeclFile::EnvVar);
        assert_eq!(d.erlang.as_ref().unwrap().spec, "28");
        assert_eq!(d.errors.len(), 1);
        assert_eq!(d.errors[0].file, t.path().join("p/.mise.toml"));
    }
}
