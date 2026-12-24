//! Installed-dependency docs from compiled modules (PK-03: "offline from compiled modules
//! via `Code.fetch_docs` when built"; ADR 0234).
//!
//! One `elixir` process per request reads the EEP-48 `Docs` chunk of every `.beam` in the
//! given `ebin` directories with `Code.fetch_docs/1` on the file path (modules are not
//! loaded, no project code runs, `mix.exs` is not evaluated) and writes one JSON document
//! to a temporary file. It still executes the project's toolchain, so it requires a
//! [`TrustedProject`] and spawns through it (G9; ADR 0131): revoking trust stops it.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use ide_mix::{ProjectModel, ToolKind, Toolchain, TrustedProject};
use ide_proc::{ExitInfo, StdioMode, StopOptions, Supervisor};
use serde::Deserialize;

use super::markdown::{SanitizedDoc, sanitize};

/// The script `elixir -e` runs: `argv = [out | ebin_dirs]`. Output schema 1.
const SCRIPT: &str = r#"
[out | dirs] = System.argv()
text = fn
  %{"en" => t} when is_binary(t) -> %{"md" => t}
  m when is_map(m) and map_size(m) > 0 ->
    case m |> Map.values() |> hd() do
      t when is_binary(t) -> %{"md" => t}
      _ -> %{"unsupported" => true}
    end
  :hidden -> %{"hidden" => true}
  _ -> %{"none" => true}
end
meta = fn m ->
  m
  |> Map.take([:deprecated, :since, :defaults])
  |> Map.new(fn {k, v} -> {k, if(is_binary(v) or is_integer(v), do: v, else: inspect(v))} end)
end
mods =
  for dir <- dirs, beam <- Enum.sort(Path.wildcard(Path.join(dir, "*.beam"))) do
    name = Path.basename(beam, ".beam")
    case Code.fetch_docs(beam) do
      {:docs_v1, _, lang, format, moduledoc, _, docs} ->
        %{
          "module" => name,
          "language" => to_string(lang),
          "format" => format,
          "moduledoc" => text.(moduledoc),
          "docs" =>
            for {{kind, n, arity}, _, sig, doc, m} <- docs do
              %{
                "kind" => to_string(kind),
                "name" => to_string(n),
                "arity" => arity,
                "signature" => Enum.filter(sig, &is_binary/1),
                "doc" => text.(doc),
                "meta" => meta.(m)
              }
            end
        }
      {:error, reason} -> %{"module" => name, "error" => inspect(reason)}
    end
  end
File.write!(out <> ".tmp", JSON.encode!(%{"schema" => 1, "modules" => mods}))
File.rename!(out <> ".tmp", out)
"#;

/// Largest output read (a few MB for the biggest packages).
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;

/// What to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledDocsRequest {
    /// `ebin` directories (`_build/dev/lib/jason/ebin`); must be inside the project.
    pub ebin_dirs: Vec<PathBuf>,
    /// The package and locked version, for resolving relative links against HexDocs.
    pub package: Option<(String, String)>,
    /// Deadline for the process.
    pub timeout: Duration,
}

impl InstalledDocsRequest {
    /// Docs of one dependency's `ebin` with a 30 s deadline.
    pub fn new(ebin: impl Into<PathBuf>) -> Self {
        Self {
            ebin_dirs: vec![ebin.into()],
            package: None,
            timeout: Duration::from_secs(30),
        }
    }
}

/// A doc string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocText {
    /// Markdown, sanitized.
    Markdown(SanitizedDoc),
    /// `@doc false` / `@moduledoc false`.
    Hidden,
    /// No docs written.
    None,
    /// Another format (Erlang's `application/erlang+html`): open HexDocs instead.
    Unsupported,
}

/// One documented function, macro, type or callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocEntry {
    /// `function`, `macro`, `type`, `callback`, `macrocallback`.
    pub kind: String,
    /// Name.
    pub name: String,
    /// Arity.
    pub arity: u32,
    /// Signatures (`encode(input, opts \\ [])`).
    pub signature: Vec<String>,
    /// The doc.
    pub doc: DocText,
    /// `@deprecated` message.
    pub deprecated: Option<String>,
    /// `@doc since:`.
    pub since: Option<String>,
}

/// One module's docs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleDocs {
    /// Module name as written in Elixir (`Jason.Encoder`) or Erlang (`cowboy_req`).
    pub module: String,
    /// `elixir` or `erlang`.
    pub language: String,
    /// The module doc.
    pub moduledoc: DocText,
    /// Entries in the chunk's order.
    pub entries: Vec<DocEntry>,
}

/// The result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledDocs {
    /// Modules with a docs chunk, by name.
    pub modules: Vec<ModuleDocs>,
    /// Modules without one (`chunk_not_found`, compiled without docs): name and reason.
    pub missing: Vec<(String, String)>,
    /// Spawn to parsed result.
    pub elapsed: Duration,
}

/// Why no docs came back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocsError {
    /// The toolchain was not resolved trusted for this project, or a directory is outside
    /// it (nothing was started).
    Untrusted,
    /// The toolchain has no `elixir`.
    NoElixir,
    /// The process could not start (trust revoked, missing executable).
    Spawn(String),
    /// It did not finish in time and was stopped.
    TimedOut(Duration),
    /// It finished without a result.
    Failed {
        /// Exit status.
        exit: Option<String>,
        /// Last lines of stderr.
        output: String,
    },
    /// The output was not the expected JSON.
    Decode(String),
}

impl std::fmt::Display for DocsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Untrusted => {
                f.write_str("trust this folder to read docs from compiled dependencies")
            }
            Self::NoElixir => f.write_str("no `elixir` executable in the project's toolchain"),
            Self::Spawn(e) => write!(f, "could not start elixir: {e}"),
            Self::TimedOut(d) => write!(f, "reading docs timed out after {:.0} s", d.as_secs_f64()),
            Self::Failed { exit, .. } => write!(
                f,
                "reading docs failed ({})",
                exit.as_deref().unwrap_or("no exit status")
            ),
            Self::Decode(e) => write!(f, "unexpected docs output: {e}"),
        }
    }
}

impl std::error::Error for DocsError {}

/// `<build path>/lib/<app>/ebin`: the probe's build path when the model is probed (it
/// already includes `MIX_ENV`), else `<root>/_build/<mix_env>`.
pub fn ebin_dir(model: &ProjectModel, app: &str, mix_env: &str) -> PathBuf {
    let build = match &model.probe {
        Some(p) => p.build_path.clone(),
        None => model.root.join("_build").join(mix_env),
    };
    build.join("lib").join(app).join("ebin")
}

#[derive(Deserialize)]
struct Out {
    schema: u32,
    modules: Vec<OutModule>,
}

#[derive(Deserialize)]
struct OutText {
    md: Option<String>,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    unsupported: bool,
}

#[derive(Deserialize)]
struct OutModule {
    module: String,
    error: Option<String>,
    #[serde(default)]
    language: String,
    moduledoc: Option<OutText>,
    #[serde(default)]
    docs: Vec<OutDoc>,
}

#[derive(Deserialize)]
struct OutMeta {
    deprecated: Option<serde_json::Value>,
    since: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct OutDoc {
    kind: String,
    name: String,
    arity: u32,
    #[serde(default)]
    signature: Vec<String>,
    doc: OutText,
    meta: OutMeta,
}

fn value_str(v: Option<serde_json::Value>) -> Option<String> {
    match v? {
        serde_json::Value::String(s) => Some(s),
        other => Some(other.to_string()),
    }
}

fn doc_text(t: Option<OutText>, base: Option<&str>) -> DocText {
    match t {
        Some(OutText { md: Some(md), .. }) => DocText::Markdown(sanitize(&md, base)),
        Some(OutText { hidden: true, .. }) => DocText::Hidden,
        Some(OutText {
            unsupported: true, ..
        }) => DocText::Unsupported,
        _ => DocText::None,
    }
}

static SEQ: AtomicU32 = AtomicU32::new(0);

/// Reads the docs of every module in `req.ebin_dirs`. Blocking (≈ 0.2–0.5 s: one VM boot);
/// call off the UI thread and keep the result per package version.
pub fn fetch_installed_docs(
    sup: &Supervisor,
    project: &TrustedProject,
    toolchain: &Toolchain,
    req: &InstalledDocsRequest,
) -> Result<InstalledDocs, DocsError> {
    let t0 = Instant::now();
    let root = project.root();
    if toolchain.trusted_for(root) != Some(project)
        || req.ebin_dirs.iter().any(|d| !project.covers(d))
    {
        return Err(DocsError::Untrusted);
    }
    let elixir = toolchain
        .tool_command(ToolKind::Elixir)
        .ok_or(DocsError::NoElixir)?;
    let out = std::env::temp_dir().join(format!(
        "iridis-hex-docs-{}-{}.json",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let spec = elixir
        .args(["-e", SCRIPT])
        .arg(&out)
        .args(&req.ebin_dirs)
        .cwd(root)
        .stdin(StdioMode::Null)
        .stdout(StdioMode::Null)
        .stderr(StdioMode::Piped);
    let mut p = project
        .spawn(sup, &spec)
        .map_err(|e| DocsError::Spawn(e.to_string()))?;
    let err = p.take_stderr().map(|mut r| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = (&mut r).take(1 << 20).read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        })
    });
    let exit = p.wait_timeout(req.timeout).ok().flatten();
    let _ = p.stop(StopOptions::with_grace(Duration::ZERO));
    let stderr = err.and_then(|h| h.join().ok()).unwrap_or_default();
    let result = read_capped(&out);
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::remove_file(out.with_extension("json.tmp"));
    let Some(exit) = exit else {
        return Err(DocsError::TimedOut(req.timeout));
    };
    let bytes = match result {
        Some(b) if exit == ExitInfo::Code(0) => b,
        _ => {
            let tail: Vec<&str> = stderr.lines().rev().take(20).collect();
            let output = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
            return Err(DocsError::Failed {
                exit: Some(format!("{exit:?}")),
                output,
            });
        }
    };
    let base = req
        .package
        .as_ref()
        .map(|(p, v)| super::hexdocs_url(p, Some(v)));
    let mut docs = parse_output(&bytes, base.as_deref())?;
    docs.elapsed = t0.elapsed();
    Ok(docs)
}

fn read_capped(p: &Path) -> Option<Vec<u8>> {
    let f = std::fs::File::open(p).ok()?;
    let mut b = Vec::new();
    f.take(MAX_OUTPUT).read_to_end(&mut b).ok()?;
    Some(b)
}

fn parse_output(bytes: &[u8], base: Option<&str>) -> Result<InstalledDocs, DocsError> {
    let out: Out = serde_json::from_slice(bytes).map_err(|e| DocsError::Decode(e.to_string()))?;
    if out.schema != 1 {
        return Err(DocsError::Decode(format!("schema {}", out.schema)));
    }
    let mut docs = InstalledDocs {
        modules: Vec::new(),
        missing: Vec::new(),
        elapsed: Duration::ZERO,
    };
    for m in out.modules {
        let name = m
            .module
            .strip_prefix("Elixir.")
            .unwrap_or(&m.module)
            .to_owned();
        if let Some(e) = m.error {
            docs.missing.push((name, e));
            continue;
        }
        let module_base = base.map(|b| format!("{}/", b.trim_end_matches('/')));
        docs.modules.push(ModuleDocs {
            module: name,
            language: m.language,
            moduledoc: doc_text(m.moduledoc, module_base.as_deref()),
            entries: m
                .docs
                .into_iter()
                .map(|d| DocEntry {
                    kind: d.kind,
                    name: d.name,
                    arity: d.arity,
                    signature: d.signature,
                    doc: doc_text(Some(d.doc), module_base.as_deref()),
                    deprecated: value_str(d.meta.deprecated),
                    since: value_str(d.meta.since),
                })
                .collect(),
        });
    }
    docs.modules.sort_by(|a, b| a.module.cmp(&b.module));
    Ok(docs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_script_output() {
        let json = br#"{"schema":1,"modules":[
          {"module":"Elixir.Demo","language":"elixir","format":"text/markdown",
           "moduledoc":{"md":"Demo <b>x</b> [Other](Other.html)"},
           "docs":[{"kind":"function","name":"hi","arity":1,"signature":["hi(name)"],
                    "doc":{"md":"Says hi."},"meta":{"since":"1.0.0"}},
                   {"kind":"function","name":"secret","arity":0,"signature":[],
                    "doc":{"hidden":true},"meta":{"deprecated":"use hi/1"}}]},
          {"module":"Elixir.NoDocs","error":":chunk_not_found"},
          {"module":"erl_mod","language":"erlang","format":"application/erlang+html",
           "moduledoc":{"unsupported":true},"docs":[]}]}"#;
        let d = parse_output(json, Some("https://demo.hexdocs.pm/1.0.0/")).unwrap();
        assert_eq!(d.modules.len(), 2);
        assert_eq!(
            d.missing,
            [("NoDocs".to_owned(), ":chunk_not_found".to_owned())]
        );
        let demo = &d.modules[0];
        assert_eq!(demo.module, "Demo");
        let DocText::Markdown(md) = &demo.moduledoc else {
            panic!()
        };
        assert_eq!(md.dropped_html, 2);
        assert!(
            md.to_markdown()
                .contains("https://demo.hexdocs.pm/1.0.0/Other.html")
        );
        assert_eq!(demo.entries[0].since.as_deref(), Some("1.0.0"));
        assert_eq!(demo.entries[1].doc, DocText::Hidden);
        assert_eq!(demo.entries[1].deprecated.as_deref(), Some("use hi/1"));
        assert_eq!(d.modules[1].moduledoc, DocText::Unsupported);
    }
}
