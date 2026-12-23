//! N-01's plain-language errors against what Elixir really says (ADR 0693): every record
//! in `tests/explain/elixir-*.txt`, captured from Elixir 1.19.7 and 1.20.5 by
//! `tests/explain/capture.exs`, gets the explanation its case expects, with the names
//! from the message and, where one is safe, a fix that turns the case's own source line
//! into the right one.
//!
//! The capture itself is gated (it needs the toolchains):
//!
//! ```sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test explain -- --ignored --nocapture
//! ```
//!
//! re-runs `capture.exs` with every Elixir 1.19 and 1.20 under
//! `~/.local/iridis-toolchains` (or `IRIDIS_TOOLCHAINS`) and checks the fixtures are still
//! what those toolchains say.

use std::path::{Path, PathBuf};

use ide_mix::explain::{Report, Topic, explain};

struct Record {
    id: String,
    from: String,
    fields: Vec<(String, String)>,
    message: String,
}

impl Record {
    fn field(&self, k: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
    }

    fn report(&self) -> Report<'_> {
        match self.from.as_str() {
            "compiler" => Report::Diagnostic {
                message: &self.message,
            },
            "runtime" => Report::Exception {
                module: self.field("exception").unwrap(),
                message: &self.message,
                code: None,
            },
            "exunit" => Report::Exception {
                module: self.field("exception").unwrap(),
                message: &self.message,
                code: self.field("expr"),
            },
            f => panic!("{}: from {f}", self.id),
        }
    }
}

fn parse(text: &str) -> Vec<Record> {
    let mut out = Vec::new();
    let mut lines = text.lines();
    while let Some(l) = lines.next() {
        let Some(id) = l.strip_prefix("## ") else {
            continue;
        };
        let mut r = Record {
            id: id.to_owned(),
            from: String::new(),
            fields: Vec::new(),
            message: String::new(),
        };
        for l in lines.by_ref() {
            if l == "message:" {
                break;
            }
            let (k, v) = l.split_once(": ").unwrap();
            if k == "from" {
                r.from = v.to_owned();
            } else {
                r.fields.push((k.to_owned(), v.to_owned()));
            }
        }
        let mut msg = Vec::new();
        for l in lines.by_ref() {
            if l == "##end" {
                break;
            }
            msg.push(l);
        }
        r.message = msg.join("\n");
        out.push(r);
    }
    out
}

fn fixtures() -> Vec<(PathBuf, Vec<Record>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/explain");
    let mut v: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|e| e == "txt")
                && p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("elixir-")
        })
        .collect();
    v.sort();
    v.into_iter()
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            (p, parse(&text))
        })
        .collect()
}

/// What each case must explain: topic, words the title or body must contain, and the
/// case's source line with what the fix makes of it (when there must be a fix).
struct Expect {
    id: &'static str,
    topic: Option<Topic>,
    words: &'static [&'static str],
    fix: Option<(&'static str, &'static str)>,
}

const fn e(id: &'static str, topic: Topic, words: &'static [&'static str]) -> Expect {
    Expect {
        id,
        topic: Some(topic),
        words,
        fix: None,
    }
}

const EXPECT: &[Expect] = &[
    e(
        "compiler.missing_end",
        Topic::MissingTerminator,
        &["`end`", "unclosed delimiter"],
    ),
    e(
        "compiler.unexpected_end",
        Topic::UnexpectedEnd,
        &["one `end` too many"],
    ),
    e(
        "compiler.undefined_local_function",
        Topic::UndefinedFunction,
        &["`greeting/1`", "`greeting`", "one argument"],
    ),
    Expect {
        id: "compiler.undefined_remote_function",
        topic: Some(Topic::UndefinedFunction),
        words: &["`String.upcse/1`", "`upcase/1`"],
        fix: Some((
            "  def shout(name), do: String.upcse(name)",
            "  def shout(name), do: String.upcase(name)",
        )),
    },
    e(
        "compiler.undefined_module",
        Topic::UndefinedModule,
        &["no module `Welcome`", "alias MyApp.Welcome"],
    ),
    Expect {
        id: "compiler.missing_alias",
        topic: Some(Topic::UndefinedModule),
        words: &["no module `Pipes`", "`alias Learn.Pipes`"],
        fix: Some((
            "  def hello(name), do: Pipes.shout(name)",
            "  def hello(name), do: Learn.Pipes.shout(name)",
        )),
    },
    e(
        "compiler.undefined_struct",
        Topic::UndefinedStruct,
        &["no struct `Person`", "defstruct"],
    ),
    e(
        "compiler.undefined_variable",
        Topic::UndefinedVariable,
        &["`nmae`"],
    ),
    Expect {
        id: "compiler.undefined_variable.1",
        topic: Some(Topic::UnusedVariable),
        words: &["`name`", "`_name`"],
        fix: Some((
            "  def hello(name), do: \"Hello, \" <> nmae",
            "  def hello(_name), do: \"Hello, \" <> nmae",
        )),
    },
    e(
        "compiler.pin_undefined",
        Topic::Pin,
        &["`^expected`", "no variable `expected`"],
    ),
    e(
        "compiler.key_literal",
        Topic::KeyError,
        &["`:nmae`", "Did you mean `:name`?"],
    ),
    e(
        "compiler.clause_literal",
        Topic::FunctionClause,
        &["`area/1`", "type checker"],
    ),
    Expect {
        id: "compiler.unused_variable",
        topic: Some(Topic::UnusedVariable),
        words: &["`greeting`"],
        fix: Some((
            "  def hello(name, greeting), do: \"Hello, \" <> name",
            "  def hello(name, _greeting), do: \"Hello, \" <> name",
        )),
    },
    e(
        "runtime.function_clause",
        Topic::FunctionClause,
        &["`Shapes.area/1`", "top to bottom"],
    ),
    e(
        "runtime.match",
        Topic::Match,
        &["`{:error, :enoent}`", "error tuple"],
    ),
    // Without the code the runtime cannot tell a pin from a plain mismatch.
    e("runtime.pin_match", Topic::Match, &["`2`"]),
    e("runtime.pin_case", Topic::CaseClause, &["`_ ->`"]),
    e(
        "runtime.undefined_remote_function",
        Topic::UndefinedFunction,
        &["`String.upcse/1`", "`defp`"],
    ),
    e(
        "runtime.undefined_module",
        Topic::UndefinedModule,
        &["no module `Welcome`"],
    ),
    e(
        "runtime.undefined_private",
        Topic::UndefinedFunction,
        &["`Secret`", "`hidden`", "private"],
    ),
    e(
        "runtime.key_dot",
        Topic::KeyError,
        &["`:nmae`", "Did you mean `:name`?"],
    ),
    e(
        "runtime.key_fetch",
        Topic::KeyError,
        &["`:nmae`", "Did you mean `:name`?"],
    ),
    e(
        "runtime.key_update",
        Topic::KeyError,
        &["`:nmae`", "update syntax"],
    ),
    e(
        "runtime.protocol_enumerable",
        Topic::Protocol,
        &["`Enumerable` doesn't work with `Integer`", "a list, a map"],
    ),
    e(
        "runtime.arithmetic",
        Topic::Arithmetic,
        &["`String.to_integer/1`"],
    ),
    e(
        "runtime.interpolate_tuple",
        Topic::Protocol,
        &[
            "`String.Chars` doesn't work with `Tuple`",
            "`inspect(value)`",
        ],
    ),
    e(
        "runtime.phoenix_no_route",
        Topic::NoRoute,
        &["`GET /hello/ada`", "`CaptureWeb.Router`"],
    ),
    e("exunit.pin_assert", Topic::Pin, &["`^name`"]),
    e(
        "exunit.equal_assert",
        Topic::Assertion,
        &["`left`", "`right`"],
    ),
];

#[test]
fn every_captured_error_is_explained() {
    let all = fixtures();
    let versions: Vec<String> = all
        .iter()
        .map(|(p, _)| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(
        versions.iter().any(|v| v.starts_with("elixir-1.19."))
            && versions.iter().any(|v| v.starts_with("elixir-1.20.")),
        "captures from Elixir 1.19 and 1.20: {versions:?}"
    );
    for (path, records) in &all {
        let name = path.file_name().unwrap().to_string_lossy();
        for x in EXPECT {
            let Some(r) = records.iter().find(|r| r.id == x.id) else {
                // Phoenix's error is captured with Phoenix loaded (the 1.20 capture).
                assert!(x.id.contains("phoenix"), "{name}: no record {}", x.id);
                continue;
            };
            let got = explain(&r.report());
            assert_eq!(got.as_ref().map(|g| g.topic), x.topic, "{name}: {}", x.id);
            let Some(g) = got else { continue };
            let text = format!("{}\n{}", g.title, g.body);
            for w in x.words {
                assert!(text.contains(w), "{name}: {}: {w:?} not in\n{text}", x.id);
            }
            assert!(
                !g.docs.is_empty()
                    && g.docs
                        .iter()
                        .all(|d| d.url.starts_with("https://hexdocs.pm/"))
            );
            assert!(g.body.len() < 700, "{name}: {}: one paragraph", x.id);
            match (x.fix, g.fixes.first()) {
                (Some((line, want)), Some(f)) => {
                    assert_eq!(f.apply(line).as_deref(), Some(want), "{name}: {}", x.id)
                }
                (None, None) => {}
                (want, got) => panic!("{name}: {}: fix {want:?}, got {got:?}", x.id),
            }
        }
        for r in records {
            assert!(
                EXPECT.iter().any(|x| x.id == r.id),
                "{name}: record {} has no expectation",
                r.id
            );
        }
    }
}

#[test]
fn a_pin_is_recognised_from_the_code_and_language_server_wording() {
    let pinned = Report::Exception {
        module: "MatchError",
        message: "no match of right hand side value:\n\n    2",
        code: Some("^expected = Function.identity(2)"),
    };
    assert_eq!(explain(&pinned).unwrap().topic, Topic::Pin);
    // The short form a language server may send for a parse error.
    let short = Report::Diagnostic {
        message: "missing terminator: end (for \"do\" starting at line 1)",
    };
    assert_eq!(explain(&short).unwrap().topic, Topic::MissingTerminator);
    let paren = Report::Diagnostic {
        message: "missing terminator: ) (for \"(\" starting at line 3)",
    };
    assert_eq!(explain(&paren).unwrap().title, "A `)` is missing");
    assert!(
        explain(&Report::Diagnostic {
            message: "module attribute @foo was set but never used"
        })
        .is_none()
    );
    assert!(
        explain(&Report::Exception {
            module: "LearnElixir.NotSolvedYet",
            message: "exercise 1 is not solved yet",
            code: None
        })
        .is_none(),
        "the exercises' own message is plain already"
    );
}

// ---- capture (gated) --------------------------------------------------------------------

fn toolchains() -> Vec<(String, PathBuf, PathBuf)> {
    let root = std::env::var_os("IRIDIS_TOOLCHAINS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap()).join(".local/iridis-toolchains")
        });
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&root) else {
        return out;
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for n in names {
        let Some(rest) = n.strip_prefix("elixir-") else {
            continue;
        };
        let Some((ver, otp)) = rest.split_once("-otp-") else {
            continue;
        };
        if !(ver.starts_with("1.19.") || ver.starts_with("1.20.")) {
            continue;
        }
        let Some(erl) = std::fs::read_dir(&root).ok().and_then(|rd| {
            rd.flatten().map(|e| e.path()).find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&format!("otp-{otp}"))
            })
        }) else {
            continue;
        };
        out.push((ver.to_owned(), root.join(&n).join("bin"), erl.join("bin")));
    }
    out
}

#[test]
#[ignore = "needs Elixir 1.19 and 1.20 toolchains (IRIDIS_ELIXIR_TESTS=1)"]
fn fixtures_are_what_elixir_says() {
    if std::env::var("IRIDIS_ELIXIR_TESTS").map_or(true, |v| v != "1") {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1");
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/explain");
    let tcs = toolchains();
    assert!(!tcs.is_empty(), "no Elixir 1.19/1.20 toolchains found");
    let out_dir = std::env::temp_dir().join(format!("iridis-explain-{}", std::process::id()));
    std::fs::create_dir_all(&out_dir).unwrap();
    for (ver, ex, erl) in tcs {
        let out = out_dir.join(format!("{ver}.txt"));
        let path = std::env::join_paths(
            [ex, erl]
                .into_iter()
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let st = std::process::Command::new("elixir")
            .env("PATH", path)
            .arg(dir.join("capture.exs"))
            .arg(&out)
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(st.success(), "capture with Elixir {ver}");
        let got = parse(&std::fs::read_to_string(&out).unwrap());
        // Same minor, any patch: compare with the committed capture of that minor.
        let minor: String = ver.split('.').take(2).collect::<Vec<_>>().join(".");
        let (_, want) = fixtures()
            .into_iter()
            .find(|(p, _)| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&format!("elixir-{minor}."))
            })
            .unwrap_or_else(|| panic!("no committed capture for Elixir {minor}"));
        for r in &got {
            // Stack lines name the toolchain's own line numbers, and a protocol error
            // lists the implementations only when protocols are consolidated (`mix run`,
            // as the 1.20 capture was): compare the rest.
            let strip = |m: &str| {
                m.lines()
                    .filter(|l| !l.trim_start().starts_with("(elixir "))
                    .map(|l| {
                        l.split(". This protocol is implemented for:")
                            .next()
                            .unwrap_or(l)
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let w = want
                .iter()
                .find(|w| w.id == r.id)
                .unwrap_or_else(|| panic!("{ver}: new case {}", r.id));
            assert_eq!(
                strip(&r.message),
                strip(&w.message),
                "Elixir {ver}: {}",
                r.id
            );
            assert!(
                explain(&r.report()).is_some() || r.id == "exunit.none",
                "{ver}: {}",
                r.id
            );
        }
    }
    let _ = std::fs::remove_dir_all(&out_dir);
}
