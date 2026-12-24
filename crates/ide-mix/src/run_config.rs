//! Run configurations (MX-04; ticket C-06; ADR 0414): named commands with arguments,
//! working directory and environment, persisted per project without secret values.
//!
//! **Secrets are never written.** An environment variable is either [`EnvValue::Plain`]
//! (its value is saved) or [`EnvValue::Secret`], which has no value at all: the value is
//! asked for when the configuration first runs in an IDE session and kept in a
//! [`SessionSecrets`], which lives in memory only and cannot be serialized. The file type
//! ([`FileEnv`]) is built from the in-memory type, so no code path can put a secret value
//! into it. [`looks_secret`] marks names like `*_TOKEN`, `*_PASSWORD`, `*_KEY` and values
//! like `postgres://user:pass@host` secret by default in the editor.
//!
//! **The file** is TOML in the app-data directory, one per project root
//! ([`file_for`]): `run-configs/<hash of the root>.toml`, with the root inside so a hash
//! collision is noticed. It is outside the project, so nothing appears in the user's Git
//! status. Writes are atomic (temporary file, then rename).
//!
//! **Running** ([`command_spec`]) needs the project's toolchain resolved trusted: Mix and
//! IEx come from the toolchain, custom programs are looked up on the toolchain's `PATH`,
//! the toolchain's environment is applied first and the configuration's on top, and the
//! working directory must be inside the project. [`job_for`] says which build-root
//! reservation the run takes through the job queue (Mix tasks until they exit; IEx and
//! servers until [`BootWatch`] sees them booted).

use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};

use ide_proc::CommandSpec;
use serde::{Deserialize, Serialize};

use crate::doctor::ToolKind;
use crate::jobs::JobKind;
use crate::toolchain::Toolchain;

/// What a configuration runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `mix <task> <args…>`.
    Mix {
        /// The task (`phx.server`, `test`, `ecto.migrate`).
        task: String,
        /// Its arguments.
        args: Vec<String>,
    },
    /// `iex -S mix <args…>` (`args` start with a task to run one, e.g. `phx.server`).
    Iex {
        /// Arguments after `mix`.
        args: Vec<String>,
    },
    /// Any program (looked up on the toolchain's `PATH`) with arguments. Never a shell
    /// string: arguments are passed as they are.
    Custom {
        /// The program.
        program: String,
        /// Its arguments.
        args: Vec<String>,
    },
}

impl Command {
    /// The command line as the user would type it (for titles and the editor).
    pub fn display(&self) -> String {
        let mut s = String::new();
        let (head, args): (&[&str], &[String]) = match self {
            Command::Mix { task, args } => {
                s.push_str("mix ");
                s.push_str(task);
                (&[], args)
            }
            Command::Iex { args } => (&["iex", "-S", "mix"], args),
            Command::Custom { program, args } => {
                push_word(&mut s, program);
                (&[], args)
            }
        };
        for h in head {
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(h);
        }
        for a in args {
            s.push(' ');
            push_word(&mut s, a);
        }
        s
    }
}

fn push_word(s: &mut String, w: &str) {
    if !w.is_empty() && !w.contains(|c: char| c.is_whitespace() || "'\"\\".contains(c)) {
        s.push_str(w);
        return;
    }
    s.push('"');
    for c in w.chars() {
        if c == '"' || c == '\\' {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('"');
}

/// An environment variable's value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvValue {
    /// Saved with the configuration.
    Plain(String),
    /// Never saved: asked for once per IDE session ([`SessionSecrets`]).
    Secret,
}

/// One environment variable of a configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvVar {
    /// Its name.
    pub name: String,
    /// Its value.
    pub value: EnvValue,
}

/// A named run configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunConfig {
    /// Shown in lists and on the terminal tab; unique within a project.
    pub name: String,
    /// What runs.
    pub command: Command,
    /// Working directory relative to the project root (`None`: the root).
    pub cwd: Option<String>,
    /// Environment set on top of the toolchain's.
    pub env: Vec<EnvVar>,
}

impl RunConfig {
    /// Names of the secret variables.
    pub fn secret_names(&self) -> impl Iterator<Item = &str> {
        self.env
            .iter()
            .filter(|e| e.value == EnvValue::Secret)
            .map(|e| e.name.as_str())
    }
}

/// True if a variable called `name` with `value` should be secret by default: names with
/// a credential word (`TOKEN`, `SECRET`, `PASSWORD`, `PASSWD`, `PASS`, `PRIVATE`,
/// `CREDENTIAL`, `AUTH`, `API_KEY`, or ending in `_KEY`), and values carrying a password
/// in a URL (`scheme://user:password@host`).
pub fn looks_secret(name: &str, value: &str) -> bool {
    let n = name.to_ascii_uppercase();
    let words = [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "PRIVATE",
        "CREDENTIAL",
        "AUTH",
        "API_KEY",
    ];
    if words.iter().any(|w| n.contains(w))
        || n.ends_with("_KEY")
        || n == "KEY"
        || n.ends_with("_PASS")
        || n == "PASS"
    {
        return true;
    }
    // scheme://user:password@host
    if let Some((_, rest)) = value.split_once("://")
        && let Some((cred, _)) = rest.split_once('@')
        && let Some((_, pass)) = cred.split_once(':')
    {
        return !pass.is_empty();
    }
    false
}

/// Secret values entered in this IDE session, by configuration and variable name. Lives
/// in memory only: it implements neither `Serialize` nor `Debug` output of values.
#[derive(Clone, Default)]
pub struct SessionSecrets {
    values: Vec<(String, String, String)>,
}

impl std::fmt::Debug for SessionSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionSecrets")
            .field("count", &self.values.len())
            .finish()
    }
}

impl SessionSecrets {
    /// The value of `var` for configuration `config`, if entered.
    pub fn get(&self, config: &str, var: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(c, v, _)| c == config && v == var)
            .map(|(_, _, s)| s.as_str())
    }

    /// Remembers `value` for this session.
    pub fn set(&mut self, config: &str, var: &str, value: String) {
        self.values.retain(|(c, v, _)| !(c == config && v == var));
        self.values.push((config.to_owned(), var.to_owned(), value));
    }

    /// Forgets the values of `config` (renamed or deleted, or "Forget secrets").
    pub fn forget(&mut self, config: &str) {
        self.values.retain(|(c, _, _)| c != config);
    }

    /// The secret names of `cfg` with no value yet.
    pub fn missing(&self, cfg: &RunConfig) -> Vec<String> {
        cfg.secret_names()
            .filter(|n| self.get(&cfg.name, n).is_none())
            .map(str::to_owned)
            .collect()
    }
}

/// A project's configurations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunConfigs {
    /// In the user's order.
    pub configs: Vec<RunConfig>,
}

/// The file format (version 1). Built only from [`RunConfigs`]; secret variables carry no
/// value field.
#[derive(Serialize, Deserialize)]
struct FileRoot {
    version: u32,
    root: String,
    #[serde(default, rename = "config")]
    configs: Vec<FileConfig>,
}

#[derive(Serialize, Deserialize)]
struct FileConfig {
    name: String,
    /// `mix`, `iex` or `custom`.
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    program: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    #[serde(default)]
    env: Vec<FileEnv>,
}

/// One variable in the file: a secret has `secret = true` and no `value`.
#[derive(Serialize, Deserialize)]
pub struct FileEnv {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    secret: bool,
}

impl From<&EnvVar> for FileEnv {
    fn from(e: &EnvVar) -> FileEnv {
        match &e.value {
            EnvValue::Plain(v) => FileEnv {
                name: e.name.clone(),
                value: Some(v.clone()),
                secret: false,
            },
            EnvValue::Secret => FileEnv {
                name: e.name.clone(),
                value: None,
                secret: true,
            },
        }
    }
}

/// Why a file could not be read.
#[derive(Debug)]
pub enum LoadError {
    /// Reading failed.
    Io(io::Error),
    /// Not a version-1 run configuration file.
    Format(String),
    /// The file belongs to another project (hash collision or a moved file).
    OtherRoot(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "reading run configurations: {e}"),
            LoadError::Format(e) => write!(f, "run configurations file: {e}"),
            LoadError::OtherRoot(r) => write!(f, "run configurations file belongs to {r}"),
        }
    }
}

/// Where `root`'s configurations live under the app-data directory `data_dir`.
pub fn file_for(data_dir: &Path, root: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in root.to_string_lossy().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let mut name = String::with_capacity(21);
    for i in (0..16).rev() {
        let d = ((h >> (i * 4)) & 0xf) as u8;
        name.push(char::from(if d < 10 { b'0' + d } else { b'a' + d - 10 }));
    }
    name.push_str(".toml");
    data_dir.join("run-configs").join(name)
}

impl RunConfigs {
    /// The configuration called `name`.
    pub fn get(&self, name: &str) -> Option<&RunConfig> {
        self.configs.iter().find(|c| c.name == name)
    }

    /// Adds `cfg`, or replaces the configuration called `replacing` (its old name).
    pub fn upsert(&mut self, replacing: Option<&str>, cfg: RunConfig) {
        let key = replacing.unwrap_or(&cfg.name).to_owned();
        match self.configs.iter_mut().find(|c| c.name == key) {
            Some(c) => *c = cfg,
            None => self.configs.push(cfg),
        }
    }

    /// Removes the configuration called `name`.
    pub fn remove(&mut self, name: &str) {
        self.configs.retain(|c| c.name != name);
    }

    /// The TOML text for `root` (never a secret value; see the module docs).
    pub fn to_toml(&self, root: &Path) -> String {
        let file = FileRoot {
            version: 1,
            root: root.to_string_lossy().into_owned(),
            configs: self
                .configs
                .iter()
                .map(|c| {
                    let (kind, task, program, args) = match &c.command {
                        Command::Mix { task, args } => ("mix", Some(task.clone()), None, args),
                        Command::Iex { args } => ("iex", None, None, args),
                        Command::Custom { program, args } => {
                            ("custom", None, Some(program.clone()), args)
                        }
                    };
                    FileConfig {
                        name: c.name.clone(),
                        kind: kind.to_owned(),
                        task,
                        program,
                        args: args.clone(),
                        cwd: c.cwd.clone(),
                        env: c.env.iter().map(FileEnv::from).collect(),
                    }
                })
                .collect(),
        };
        let mut s = String::from(
            "# Iridis run configurations. Secret values are never stored here:\n\
             # variables with `secret = true` are asked for once per session.\n",
        );
        s.push_str(&toml::to_string(&file).unwrap_or_default());
        s
    }

    /// Parses `text`, checking it belongs to `root`.
    pub fn from_toml(text: &str, root: &Path) -> Result<RunConfigs, LoadError> {
        let f: FileRoot = toml::from_str(text).map_err(|e| LoadError::Format(e.to_string()))?;
        if f.version != 1 {
            return Err(LoadError::Format(format!("version {}", f.version)));
        }
        if Path::new(&f.root) != root {
            return Err(LoadError::OtherRoot(f.root));
        }
        let mut configs = Vec::with_capacity(f.configs.len());
        for c in f.configs {
            let command = match c.kind.as_str() {
                "mix" => Command::Mix {
                    task: c.task.unwrap_or_default(),
                    args: c.args,
                },
                "iex" => Command::Iex { args: c.args },
                "custom" => Command::Custom {
                    program: c.program.unwrap_or_default(),
                    args: c.args,
                },
                k => return Err(LoadError::Format(format!("unknown kind `{k}`"))),
            };
            let env = c
                .env
                .into_iter()
                .map(|e| EnvVar {
                    name: e.name,
                    // A value next to `secret = true` (hand-edited) is ignored, never used.
                    value: if e.secret {
                        EnvValue::Secret
                    } else {
                        EnvValue::Plain(e.value.unwrap_or_default())
                    },
                })
                .collect();
            configs.push(RunConfig {
                name: c.name,
                command,
                cwd: c.cwd,
                env,
            });
        }
        Ok(RunConfigs { configs })
    }

    /// Reads `root`'s configurations from `file` (none if it does not exist).
    pub fn load(file: &Path, root: &Path) -> Result<RunConfigs, LoadError> {
        match std::fs::read_to_string(file) {
            Ok(t) => RunConfigs::from_toml(&t, root),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(RunConfigs::default()),
            Err(e) => Err(LoadError::Io(e)),
        }
    }

    /// Writes `root`'s configurations to `file` atomically (removes it when empty).
    pub fn save(&self, file: &Path, root: &Path) -> io::Result<()> {
        if self.configs.is_empty() {
            return match std::fs::remove_file(file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Through the one safe writer (ADR 1070).
        const OPTS: ide_write::Options = ide_write::Options::new("iridis-runs");
        ide_write::write(file, self.to_toml(root).as_bytes(), &OPTS).map(|_| ())
    }
}

/// Why a configuration cannot start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// The toolchain may not run anything (untrusted or revoked) or lacks this tool.
    Tool(ToolKind),
    /// The project is not trusted.
    Untrusted,
    /// The custom program was not found on the toolchain's `PATH`.
    NotFound(String),
    /// The command is empty.
    Empty,
    /// The working directory is outside the project or does not exist.
    Cwd(String),
    /// These secret variables have no value in this session yet.
    MissingSecrets(Vec<String>),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildError::Tool(t) => write!(f, "`{}` was not found in the toolchain", t.name()),
            BuildError::Untrusted => f.write_str("the folder is not trusted"),
            BuildError::NotFound(p) => write!(f, "`{p}` was not found on the toolchain's PATH"),
            BuildError::Empty => f.write_str("the command is empty"),
            BuildError::Cwd(d) => write!(f, "the directory `{d}` is not inside the project"),
            BuildError::MissingSecrets(n) => write!(f, "values needed for {}", n.join(", ")),
        }
    }
}

/// The working directory of `cfg` in `root`: inside the project (no `..` escape) and
/// existing.
pub fn cwd_of(cfg: &RunConfig, root: &Path) -> Result<PathBuf, BuildError> {
    let Some(rel) = cfg.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(root.to_owned());
    };
    let p = Path::new(rel);
    let mut out = root.to_owned();
    for c in p.components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir => {}
            _ => return Err(BuildError::Cwd(rel.to_owned())),
        }
    }
    if !out.is_dir() {
        return Err(BuildError::Cwd(rel.to_owned()));
    }
    Ok(out)
}

/// The command that runs `cfg` in `root` with `toolchain` (resolved trusted) and this
/// session's secret values (see the module docs). Spawn it through the project's
/// [`TrustedProject`](crate::TrustedProject) so revoking trust stops it.
pub fn command_spec(
    cfg: &RunConfig,
    root: &Path,
    toolchain: &Toolchain,
    secrets: &SessionSecrets,
) -> Result<CommandSpec, BuildError> {
    if !toolchain.trust.may_run() || toolchain.trusted_for(root).is_none() {
        return Err(BuildError::Untrusted);
    }
    let missing = secrets.missing(cfg);
    if !missing.is_empty() {
        return Err(BuildError::MissingSecrets(missing));
    }
    let cwd = cwd_of(cfg, root)?;
    let mut spec = match &cfg.command {
        Command::Mix { task, args } => {
            if task.trim().is_empty() {
                return Err(BuildError::Empty);
            }
            toolchain
                .command(ToolKind::Mix)
                .ok_or(BuildError::Tool(ToolKind::Mix))?
                .arg(task)
                .args(args)
        }
        Command::Iex { args } => toolchain
            .command(ToolKind::Iex)
            .ok_or(BuildError::Tool(ToolKind::Iex))?
            .args(["-S", "mix"])
            .args(args),
        Command::Custom { program, args } => {
            let program = program.trim();
            if program.is_empty() {
                return Err(BuildError::Empty);
            }
            let exe = find_program(program, toolchain, &cwd)
                .ok_or_else(|| BuildError::NotFound(program.to_owned()))?;
            toolchain.apply_env(CommandSpec::new(exe)).args(args)
        }
    };
    spec = spec.cwd(&cwd);
    Ok(with_config_env(spec, cfg, secrets))
}

/// `cfg`'s variables set on `spec`, each value exactly as typed: `=`, `;`, quotes, spaces
/// and an empty value are kept, and `$NAME` is not expanded (the program gets the text;
/// JB-22, ADR 1127). Secrets take this session's value.
fn with_config_env(
    mut spec: CommandSpec,
    cfg: &RunConfig,
    secrets: &SessionSecrets,
) -> CommandSpec {
    for e in &cfg.env {
        let v = match &e.value {
            EnvValue::Plain(v) => v.as_str(),
            EnvValue::Secret => secrets.get(&cfg.name, &e.name).unwrap_or_default(),
        };
        spec = spec.env(&e.name, v);
    }
    spec
}

/// `program`: a path (relative to `cwd` when it has a separator), or a name on the
/// toolchain's `PATH` (falling back to the IDE's), with `.exe`/`.bat`/`.cmd` tried on
/// Windows.
fn find_program(program: &str, toolchain: &Toolchain, cwd: &Path) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.components().count() > 1 || p.is_absolute() {
        let full = if p.is_absolute() {
            p.to_owned()
        } else {
            cwd.join(p)
        };
        return full.is_file().then_some(full);
    }
    let path: Option<OsString> = toolchain
        .env
        .iter()
        .find(|(k, _)| k == "PATH" || (cfg!(windows) && k.eq_ignore_ascii_case("Path")))
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var_os("PATH"));
    let path = path?;
    let exts: &[&str] = if cfg!(windows) {
        &["", ".exe", ".bat", ".cmd"]
    } else {
        &[""]
    };
    for dir in std::env::split_paths(&path) {
        for e in exts {
            let mut name = OsString::from(program);
            name.push(e);
            let c = dir.join(&name);
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

/// What a run holds in the job queue while it starts (`None`: no reservation, custom
/// programs). `(kind, args, until_exit)`: Mix tasks hold the build root until they exit;
/// IEx sessions and servers until [`BootWatch`] reports them booted.
pub fn job_for(cfg: &RunConfig) -> Option<(JobKind, Vec<String>, bool)> {
    let kind_of = |task: &str| match task {
        "compile" => JobKind::Compile,
        "deps.get" => JobKind::DepsGet,
        "deps.compile" => JobKind::DepsCompile,
        "test" => JobKind::Test,
        "format" => JobKind::Format,
        t => JobKind::Task(t.to_owned()),
    };
    match &cfg.command {
        Command::Mix { task, args } => {
            let long =
                task == "phx.server" || (task == "run" && args.iter().any(|a| a == "--no-halt"));
            Some((kind_of(task), args.clone(), !long))
        }
        Command::Iex { args } => match args.split_first() {
            Some((t, rest)) if !t.starts_with('-') => Some((kind_of(t), rest.to_vec(), false)),
            _ => Some((JobKind::Task("run".to_owned()), args.clone(), false)),
        },
        Command::Custom { .. } => None,
    }
}

/// `MIX_ENV` as the configuration sets it (for the job queue's build root).
pub fn mix_env_of(cfg: &RunConfig) -> Option<&str> {
    cfg.env
        .iter()
        .find_map(|e| match (&e.value, e.name.as_str()) {
            (EnvValue::Plain(v), "MIX_ENV") => Some(v.as_str()),
            _ => None,
        })
}

/// Watches a starting IEx session or server's output for the end of its compile, so the
/// build-root reservation can be released (see [`job_for`]): booted at the IEx prompt, or
/// at the first line after compiling that is not compiler output.
#[derive(Debug, Default)]
pub struct BootWatch {
    line: Vec<u8>,
    open: i32,
    booted: bool,
}

impl BootWatch {
    /// Feeds output (ANSI sequences are ignored); returns true once booted.
    pub fn feed(&mut self, chunk: &[u8]) -> bool {
        if self.booted {
            return true;
        }
        let mut esc = false;
        for &b in chunk {
            if esc {
                // Skip to the final byte of a CSI/escape sequence.
                if (0x40..=0x7e).contains(&b) && b != b'[' {
                    esc = false;
                }
                continue;
            }
            match b {
                0x1b => esc = true,
                b'\n' | b'\r' => {
                    if !self.line.is_empty() && self.line_done() {
                        self.booted = true;
                        return true;
                    }
                    self.line.clear();
                }
                _ if self.line.len() < 512 => self.line.push(b),
                _ => {}
            }
        }
        // The IEx prompt has no newline after it.
        if self.line.starts_with(b"iex(") && self.open <= 0 {
            self.booted = true;
        }
        self.booted
    }

    fn line_done(&mut self) -> bool {
        let l = String::from_utf8_lossy(&self.line);
        let t = l.trim_start();
        if t.starts_with("Compiling ") {
            self.open += 1;
            return false;
        }
        if t.starts_with("Generated ") {
            self.open -= 1;
            return false;
        }
        let compiler = t.starts_with("==> ")
            || t.starts_with("warning:")
            || t.starts_with("error:")
            || t.starts_with("│")
            || t.starts_with("└─")
            || t.starts_with("Erlang/OTP ")
            || t.starts_with("Unchecked dependencies")
            || t.starts_with("* ")
            || l.starts_with(' ')
            || l.starts_with('\t')
            || t.is_empty();
        !compiler && self.open <= 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> RunConfig {
        RunConfig {
            name: "Server".into(),
            command: Command::Iex {
                args: vec!["phx.server".into()],
            },
            cwd: Some("apps/web".into()),
            env: vec![
                EnvVar {
                    name: "MIX_ENV".into(),
                    value: EnvValue::Plain("dev".into()),
                },
                EnvVar {
                    name: "STRIPE_SECRET".into(),
                    value: EnvValue::Secret,
                },
            ],
        }
    }

    #[test]
    fn secrets_are_never_written() {
        let root = Path::new("/work/shop");
        let mut secrets = SessionSecrets::default();
        secrets.set("Server", "STRIPE_SECRET", "sk_live_do_not_write".into());
        let configs = RunConfigs {
            configs: vec![cfg()],
        };
        let text = configs.to_toml(root);
        assert!(!text.contains("sk_live"), "{text}");
        assert!(text.contains("secret = true"), "{text}");
        assert!(text.contains("value = \"dev\""), "{text}");
        assert!(!format!("{secrets:?}").contains("sk_live"));
        // Round trip.
        assert_eq!(RunConfigs::from_toml(&text, root).unwrap(), configs);
        // A value next to `secret = true` (hand-edited) is dropped, never used.
        let edited = text.replace("\nsecret = true", "\nsecret = true\nvalue = \"leak\"");
        assert_ne!(edited, text);
        let back = RunConfigs::from_toml(&edited, root).unwrap();
        assert_eq!(back.configs[0].env[1].value, EnvValue::Secret);
        assert!(!back.to_toml(root).contains("leak"));
        // Another project's file is refused.
        assert!(matches!(
            RunConfigs::from_toml(&text, Path::new("/other")),
            Err(LoadError::OtherRoot(_))
        ));
    }

    #[test]
    fn save_and_load_through_a_file() {
        let dir = std::env::temp_dir().join(format!("iridis-runcfg-{}", std::process::id()));
        let root = dir.join("proj");
        let file = file_for(&dir, &root);
        assert!(file.starts_with(dir.join("run-configs")));
        assert_eq!(file, file_for(&dir, &root), "stable");
        assert_ne!(file, file_for(&dir, &dir.join("other")));
        assert_eq!(
            RunConfigs::load(&file, &root).unwrap(),
            RunConfigs::default()
        );
        let mut c = RunConfigs::default();
        c.upsert(None, cfg());
        let mut renamed = cfg();
        renamed.name = "Web".into();
        c.upsert(Some("Server"), renamed);
        assert_eq!(c.configs.len(), 1);
        c.save(&file, &root).unwrap();
        let back = RunConfigs::load(&file, &root).unwrap();
        assert_eq!(back.configs[0].name, "Web");
        let bytes = std::fs::read_to_string(&file).unwrap();
        assert!(
            !bytes.contains("value = \"\""),
            "no empty value for the secret"
        );
        c.remove("Web");
        c.save(&file, &root).unwrap();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secret_heuristics() {
        for n in [
            "GITHUB_TOKEN",
            "DB_PASSWORD",
            "SECRET_KEY_BASE",
            "AWS_SECRET_ACCESS_KEY",
            "STRIPE_API_KEY",
            "SMTP_PASS",
            "auth_header",
        ] {
            assert!(looks_secret(n, "x"), "{n}");
        }
        for n in ["MIX_ENV", "PORT", "PHX_HOST", "KEYBOARD", "PASSENGERS"] {
            assert!(!looks_secret(n, "x"), "{n}");
        }
        assert!(looks_secret("DATABASE_URL", "postgres://u:hunter2@db/x"));
        assert!(!looks_secret("DATABASE_URL", "postgres://db/x"));
        assert!(!looks_secret("DATABASE_URL", "ecto://u@db/x"));
    }

    #[test]
    fn session_secrets_and_missing() {
        let mut s = SessionSecrets::default();
        assert_eq!(s.missing(&cfg()), ["STRIPE_SECRET"]);
        s.set("Server", "STRIPE_SECRET", "v".into());
        assert!(s.missing(&cfg()).is_empty());
        s.forget("Server");
        assert_eq!(s.missing(&cfg()).len(), 1);
    }

    #[test]
    fn commands_display_and_jobs() {
        assert_eq!(cfg().command.display(), "iex -S mix phx.server");
        let c = Command::Custom {
            program: "bin/run".into(),
            args: vec!["a b".into(), "x\"y".into()],
        };
        assert_eq!(c.display(), r#"bin/run "a b" "x\"y""#);
        let (k, args, until_exit) = job_for(&cfg()).unwrap();
        assert_eq!((k.task(), args.len(), until_exit), ("phx.server", 0, false));
        let m = RunConfig {
            command: Command::Mix {
                task: "test".into(),
                args: vec!["--stale".into()],
            },
            ..cfg()
        };
        let (k, args, until_exit) = job_for(&m).unwrap();
        assert_eq!(
            (k, args, until_exit),
            (JobKind::Test, vec!["--stale".into()], true)
        );
        let iex = RunConfig {
            command: Command::Iex { args: vec![] },
            ..cfg()
        };
        assert_eq!(job_for(&iex).unwrap().0.task(), "run");
        assert_eq!(mix_env_of(&cfg()), Some("dev"));
    }

    /// JB-22: values with `=`, `;`, newlines, quotes, JSON, `$NAME`, spaces at either end,
    /// non-ASCII and the empty value survive a save and a load byte for byte, and reach
    /// the program exactly (`env` prints what it got).
    #[cfg(unix)]
    #[test]
    fn environment_values_survive_save_load_and_spawn() {
        let values = [
            ("A_EQ", "a=b=c"),
            ("A_SEMI", "x;y;z"),
            ("A_NL", "line1\nline2"),
            ("A_JSON", r#"{"k": "v=1", "q": "\"quoted\""}"#),
            ("A_DOLLAR", "$HOME and ${PATH} and %APPDATA%"),
            ("A_SPACES", "  padded  "),
            ("A_QUOTES", r#"'single' "double" `back`"#),
            ("A_UNICODE", "é ✓ 日本"),
            ("A_EMPTY", ""),
        ];
        let dir = std::env::temp_dir().join(format!("iridis-runenv-{}", std::process::id()));
        let root = dir.join("proj");
        let file = file_for(&dir, &root);
        let c = RunConfig {
            name: "Env".into(),
            command: Command::Custom {
                program: "/usr/bin/env".into(),
                args: vec![],
            },
            cwd: None,
            env: values
                .iter()
                .map(|(n, v)| EnvVar {
                    name: (*n).into(),
                    value: EnvValue::Plain((*v).into()),
                })
                .collect(),
        };
        let mut cs = RunConfigs::default();
        cs.upsert(None, c);
        cs.save(&file, &root).unwrap();
        let back = RunConfigs::load(&file, &root).unwrap();
        assert_eq!(back, cs);
        let spec = with_config_env(
            CommandSpec::new("/usr/bin/env")
                .arg("-0")
                .stdout(ide_proc::StdioMode::Piped),
            &back.configs[0],
            &SessionSecrets::default(),
        );
        let sup = ide_proc::Supervisor::new();
        let mut p = sup.spawn(&spec).unwrap();
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut p.take_stdout().unwrap(), &mut out).unwrap();
        p.wait_timeout(std::time::Duration::from_secs(10)).unwrap();
        let got: Vec<String> = out
            .split(|b| *b == 0)
            .map(|e| String::from_utf8_lossy(e).into_owned())
            .collect();
        for (n, v) in values {
            let want = format!("{n}={v}");
            assert!(got.contains(&want), "{want:?} not in what env got");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cwd_stays_inside_the_project() {
        let root = std::env::temp_dir();
        let mut c = cfg();
        c.cwd = Some("../etc".into());
        assert!(matches!(cwd_of(&c, &root), Err(BuildError::Cwd(_))));
        c.cwd = Some("/etc".into());
        assert!(matches!(cwd_of(&c, &root), Err(BuildError::Cwd(_))));
        c.cwd = None;
        assert_eq!(cwd_of(&c, &root).unwrap(), root);
        c.cwd = Some("./".into());
        assert_eq!(cwd_of(&c, &root).unwrap(), root);
    }

    #[test]
    fn boot_watch_waits_for_the_compile() {
        let mut w = BootWatch::default();
        assert!(!w.feed(b"==> phoenix\r\nCompiling 71 files (.ex)\r\n"));
        assert!(!w.feed(b"    warning: unused\r\n    \xe2\x94\x82\r\n"));
        assert!(!w.feed(b"Generated phoenix app\r\n==> shop\r\nCompiling 3 files (.ex)\r\nGenerated shop app\r\n"));
        assert!(w.feed(b"\x1b[32m[info] Running ShopWeb.Endpoint with Bandit\x1b[0m\r\n"));
        let mut w = BootWatch::default();
        assert!(!w.feed(b"Erlang/OTP 29 [erts-17]\r\n\r\nCompiling 1 file (.ex)\r\n"));
        assert!(!w.feed(b"iex(1)> "), "the prompt cannot come mid-compile");
        let mut w = BootWatch::default();
        assert!(w.feed(b"Erlang/OTP 29\r\n\r\nInteractive Elixir (1.20.5)\r\niex(1)> "));
    }
}
