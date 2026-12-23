//! What the dump script ([`crate::SCRIPT`]) writes, and what the static reader
//! ([`crate::statics`]) produces from an `init.lua` or `init.vim`: one shape for both, so
//! translation does not care where a mapping came from.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

/// The effective state of a Neovim config.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dump {
    /// The dump format (1).
    #[serde(default)]
    pub format: u32,
    /// Neovim's version (`0.11.4`); empty from the static reader.
    #[serde(default)]
    pub nvim: String,
    /// `g:mapleader` (`None`: Vim's default, backslash).
    #[serde(default)]
    pub leader: Option<String>,
    /// `g:maplocalleader`.
    #[serde(default)]
    pub localleader: Option<String>,
    /// Option values by name (`shiftwidth` → 2, `clipboard` → "unnamedplus").
    #[serde(default, deserialize_with = "map_or_empty")]
    pub options: BTreeMap<String, serde_json::Value>,
    /// Every mapping, global and buffer-local.
    #[serde(default, deserialize_with = "seq_or_empty")]
    pub maps: Vec<RawMap>,
    /// lazy.nvim's key specs: the real right-hand side behind a lazy-loading stub.
    #[serde(default, deserialize_with = "seq_or_empty")]
    pub keys: Vec<KeySpec>,
    /// LazyVim's LSP keys (`servers["*"].keys`), made when a language server attaches.
    #[serde(default, deserialize_with = "seq_or_empty")]
    pub lsp_keys: Vec<KeySpec>,
    /// The plugin manager (`lazy.nvim`, `vim.pack`, `packer`).
    #[serde(default)]
    pub manager: Option<String>,
    /// Plugin names.
    #[serde(default, deserialize_with = "seq_or_empty")]
    pub plugins: Vec<String>,
    /// The last lines of `:messages` (errors from the config show here).
    #[serde(default, deserialize_with = "seq_or_empty")]
    pub messages: Vec<String>,
    /// Steps of the dump that failed.
    #[serde(default, deserialize_with = "seq_or_empty")]
    pub notes: Vec<String>,
    /// The script's own failure (then the rest is empty).
    #[serde(default)]
    pub error: Option<String>,
    /// How long Neovim took from `--cmd` to the dump.
    #[serde(default)]
    pub elapsed_ms: Option<u64>,
    /// Neovim's directories, for [`Dump::redact`]; removed by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Paths>,
}

/// Neovim's directories as the script saw them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Paths {
    /// `stdpath("config")`.
    #[serde(default)]
    pub config: Option<String>,
    /// `stdpath("data")` (plugins live here).
    #[serde(default)]
    pub data: Option<String>,
    /// `stdpath("state")`.
    #[serde(default)]
    pub state: Option<String>,
    /// `stdpath("cache")`.
    #[serde(default)]
    pub cache: Option<String>,
    /// `$VIMRUNTIME`.
    #[serde(default)]
    pub runtime: Option<String>,
    /// The home folder.
    #[serde(default)]
    pub home: Option<String>,
}

/// One mapping from `nvim_get_keymap` / `nvim_buf_get_keymap`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RawMap {
    /// Neovim's mode letter: `n`, `x`, `s`, `v` (x and s), `o`, `i`, `c`, `t`, `l`, `!`
    /// (i and c), or a space (n, x, s and o: `:map`).
    pub mode: String,
    /// The keys, in Neovim's notation, the leader already replaced (`" ff"`, `<C-H>`).
    pub lhs: String,
    /// The keys or command it runs (none for a Lua callback).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rhs: Option<String>,
    /// Its `desc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    /// Not remapped (`noremap`).
    #[serde(default)]
    pub noremap: bool,
    /// An `<expr>` mapping (its keys are computed when pressed).
    #[serde(default)]
    pub expr: bool,
    /// `global`, or the buffer-local kind: `lsp` (made on LspAttach), `git` (gitsigns'
    /// on_attach).
    #[serde(default = "global")]
    pub scope: String,
    /// A Lua callback, when the mapping has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback: Option<Callback>,
    /// The script that made it (Vim script mappings, Neovim 0.10 and later).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    /// Its line in that script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lnum: Option<u32>,
    /// The same as before the config ran: one of Neovim's own defaults.
    #[serde(default)]
    pub default: bool,
}

fn global() -> String {
    "global".to_owned()
}

/// Where a Lua function was defined.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Callback {
    /// `@/path/file.lua` (Lua), `=[C]` (C).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The line it is defined on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    /// `Lua`, `C` or `main` (`debug.getinfo`'s `what`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// The function's first lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Its string upvalues (`LazyVim.pick("files")` keeps `files`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upvalues: Vec<String>,
}

/// A key spec (lazy.nvim `keys = {…}`, LazyVim LSP keys).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeySpec {
    /// The plugin whose spec it is.
    #[serde(default)]
    pub plugin: Option<String>,
    /// The language server (LazyVim LSP keys; `*` for all).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// The keys as written (`<leader>ff`).
    pub lhs: String,
    /// The mode letters (`n` when none).
    #[serde(default)]
    pub mode: Option<String>,
    /// Its `desc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    /// The keys or command, when not a function.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rhs: Option<String>,
    /// The function, when one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback: Option<Callback>,
    /// Only for these file types.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "seq_or_empty"
    )]
    pub ft: Vec<String>,
}

/// An empty Lua table is encoded as `[]`; a map field may also come as `{}` and a list as
/// `{}`.
fn seq_or_empty<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    #[allow(dead_code)]
    enum Either<T> {
        Seq(Vec<T>),
        Map(BTreeMap<String, serde::de::IgnoredAny>),
        Null(()),
    }
    Ok(match Either::<T>::deserialize(d)? {
        Either::Seq(v) => v,
        Either::Map(_) | Either::Null(()) => Vec::new(),
    })
}

fn map_or_empty<'de, D>(d: D) -> Result<BTreeMap<String, serde_json::Value>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    #[allow(dead_code)]
    enum Either {
        Map(BTreeMap<String, serde_json::Value>),
        Seq(Vec<serde::de::IgnoredAny>),
        Null(()),
    }
    Ok(match Either::deserialize(d)? {
        Either::Map(m) => m,
        Either::Seq(_) | Either::Null(()) => BTreeMap::new(),
    })
}

impl Dump {
    /// Parses the script's output.
    pub fn parse(json: &str) -> Result<Dump, String> {
        serde_json::from_str(json).map_err(|e| format!("Neovim's output is not readable: {e}"))
    }

    /// Replaces Neovim's directories in every path and message with `$CONFIG`, `$DATA`,
    /// `$STATE`, `$CACHE`, `$VIMRUNTIME` and `~`, and drops [`Dump::paths`]: the report
    /// shows short paths, and a stored dump (the test fixtures) holds no one's home.
    pub fn redact(&mut self) {
        let Some(p) = self.paths.take() else {
            return;
        };
        let mut pairs: Vec<(String, &str)> = Vec::new();
        for (dir, name) in [
            (&p.config, "$CONFIG"),
            (&p.data, "$DATA"),
            (&p.state, "$STATE"),
            (&p.cache, "$CACHE"),
            (&p.runtime, "$VIMRUNTIME"),
            (&p.home, "~"),
        ] {
            if let Some(d) = dir.as_deref().map(|d| d.trim_end_matches(['/', '\\']))
                && d.len() > 1
            {
                pairs.push((d.to_owned(), name));
                // Windows paths come with either separator.
                if d.contains('\\') {
                    pairs.push((d.replace('\\', "/"), name));
                }
            }
        }
        // Longest first: the config dir is inside the home.
        pairs.sort_by_key(|(d, _)| std::cmp::Reverse(d.len()));
        let fix = |s: &mut String| {
            for (d, name) in &pairs {
                if s.contains(d.as_str()) {
                    *s = s.replace(d.as_str(), name);
                }
            }
        };
        let fix_cb = |c: &mut Option<Callback>| {
            if let Some(c) = c
                && let Some(s) = &mut c.source
            {
                fix(s);
            }
        };
        for m in &mut self.maps {
            fix_cb(&mut m.callback);
            if let Some(s) = &mut m.script {
                fix(s);
            }
            if let Some(s) = &mut m.rhs {
                fix(s);
            }
        }
        for k in self.keys.iter_mut().chain(self.lsp_keys.iter_mut()) {
            fix_cb(&mut k.callback);
        }
        for s in self.messages.iter_mut().chain(self.notes.iter_mut()) {
            fix(s);
        }
        if let Some(e) = &mut self.error {
            fix(e);
        }
    }

    /// A stable JSON for the fixtures: sorted lists, no timing.
    pub fn to_fixture_json(&self) -> String {
        let mut d = self.clone();
        d.elapsed_ms = None;
        d.maps.sort_by(|a, b| {
            (&a.scope, &a.mode, &a.lhs, a.default).cmp(&(&b.scope, &b.mode, &b.lhs, b.default))
        });
        let key = |k: &KeySpec| {
            (
                k.plugin.clone(),
                k.server.clone(),
                k.mode.clone(),
                k.lhs.clone(),
            )
        };
        d.keys.sort_by_key(key);
        d.lsp_keys.sort_by_key(key);
        // The blocking proxy's port changes every run.
        for m in &mut d.messages {
            *m = scrub_port(m);
        }
        let mut s = serde_json::to_string_pretty(&d).unwrap_or_default();
        s.push('\n');
        s
    }

    /// The value of a boolean option.
    pub fn bool_option(&self, name: &str) -> Option<bool> {
        match self.options.get(name)? {
            serde_json::Value::Bool(b) => Some(*b),
            serde_json::Value::Number(n) => n.as_i64().map(|n| n != 0),
            _ => None,
        }
    }

    /// The value of a number option.
    pub fn int_option(&self, name: &str) -> Option<i64> {
        match self.options.get(name)? {
            serde_json::Value::Number(n) => n.as_i64(),
            serde_json::Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    /// The value of a string option.
    pub fn str_option(&self, name: &str) -> Option<String> {
        match self.options.get(name)? {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Array(a) => Some(
                a.iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            _ => None,
        }
    }
}

/// `127.0.0.1 port 41234` and `127.0.0.1:41234` as `127.0.0.1 port <proxy>`.
fn scrub_port(s: &str) -> String {
    let mut out = s.to_owned();
    for pat in ["127.0.0.1 port ", "127.0.0.1:"] {
        let mut from = 0;
        while let Some(i) = out[from..].find(pat) {
            let at = from + i + pat.len();
            let digits = out[at..].chars().take_while(char::is_ascii_digit).count();
            if digits == 0 {
                from = at;
                continue;
            }
            out.replace_range(at..at + digits, "<proxy>");
            from = at + "<proxy>".len();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_tables_and_missing_fields_parse() {
        let d =
            Dump::parse(r#"{"format":1,"maps":{},"options":[],"keys":[],"plugins":{}}"#).unwrap();
        assert!(d.maps.is_empty() && d.options.is_empty() && d.plugins.is_empty());
        let d = Dump::parse(r#"{"maps":[{"mode":"n","lhs":"x"}]}"#).unwrap();
        assert_eq!(d.maps[0].scope, "global");
        assert!(Dump::parse("not json").is_err());
    }

    #[test]
    fn redaction_removes_every_directory() {
        let mut d = Dump {
            paths: Some(Paths {
                config: Some("/home/someone/.config/nvim".into()),
                data: Some("/home/someone/.local/share/nvim".into()),
                runtime: Some("/opt/nvim/share/nvim/runtime".into()),
                home: Some("/home/someone".into()),
                ..Paths::default()
            }),
            maps: vec![RawMap {
                mode: "n".into(),
                lhs: "x".into(),
                callback: Some(Callback {
                    source: Some("@/home/someone/.local/share/nvim/lazy/x/init.lua".into()),
                    ..Callback::default()
                }),
                script: Some("/home/someone/.config/nvim/init.vim".into()),
                ..RawMap::default()
            }],
            messages: vec!["E5113: /home/someone/notes.lua:1".into()],
            ..Dump::default()
        };
        d.redact();
        assert!(d.paths.is_none());
        assert_eq!(
            d.maps[0].callback.as_ref().unwrap().source.as_deref(),
            Some("@$DATA/lazy/x/init.lua")
        );
        assert_eq!(d.maps[0].script.as_deref(), Some("$CONFIG/init.vim"));
        assert_eq!(d.messages[0], "E5113: ~/notes.lua:1");
        assert!(!d.to_fixture_json().contains("someone"));
    }
}
