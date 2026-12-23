//! DBG-06 acceptance on a real Phoenix app: line fidelity. The breakable-line tables of the
//! variables module (`tests/support/variables.ex`: `Shop.Stepping.Vars` and
//! `Shop.Stepping.Lines`) match their snapshots; stepping a four-stage pipeline shows each
//! stage's value; breakpoints on `case`, `cond`, `if` and `with … else` clause heads stop
//! only when their clause is taken; a one-line `fn` and a comprehension's body stop; a line
//! only a macro's code holds says which macro; and the fixture's own test suite passes with
//! every project module instrumented, with no compiler warning the line pass would add.
//!
//! Ignored by default (no BEAM toolchain in plain test runs):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh   # an OTP 29 cell first on PATH
//! IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test lines_elixir \
//!     -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Dependencies of the fixture copy come from the local Hex cache (`HEX_OFFLINE=1`), never
//! hex.pm.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

#[path = "support/phoenix.rs"]
mod phoenix;

use std::sync::Arc;

use ide_debug::decode::{Status, StopReason};
use ide_debug::model::{EvalGate, Paused};
use ide_debug::session::{DebugSession, wait_for};
use ide_runtime::helper::{NodeId, TermTree};
use phoenix::*;

const VARS: &str = "lib/shop/variables.ex";

/// `Shop.Stepping.Vars`'s breakable lines: `line kind [label]`. Kinds: `line`, the
/// compiler's own; `stage`, a pipeline stage; `clause`, a clause head; `body`, a clause's
/// first line when that is a literal; `condition`, a `case`'s subject or a `cond`'s or a
/// comprehension's condition on a line of its own; `branch`, a `case`, `cond` or `if` on the
/// line after the `x =` it binds (which takes that line); `element`, an element of a tuple,
/// list or map on a line of its own. Before DBG-06 lines 57, 65, 72, 81 and 89 were not
/// breakable, 53 and 55 were out of order, and the stops of 65 and 72 were on 64 and 71
/// (ADRs 0871, 0874).
const VARS_LINES: &str = "\
38 line
39 line
40 line
45 line
46 line
47 line
48 line
53 line
55 stage Enum.map
56 stage Enum.filter
57 stage Enum.sum
59 line
65 branch
66 line
67 line
68 line
72 branch
73 condition
74 line
77 clause
78 line
79 line
81 line
87 line
88 line
89 line
92 line
97 line
98 line
99 line
100 line
101 line
106 line
107 line
108 line
109 line
114 line
115 line
116 line
121 line
122 line
125 line
128 line
129 line
134 line
";

/// `Shop.Stepping.Lines`'s breakable lines.
const LINES_LINES: &str = "\
143 line
144 line
145 line
150 line
152 stage Enum.map
153 stage Enum.filter
154 stage Enum.map
155 stage Enum.join
157 line
163 branch
164 clause
165 body
167 clause
168 line
170 clause
171 body
175 branch
176 condition
177 body
179 clause
180 body
184 branch
185 body
187 body
190 clause
191 clause
192 line
194 clause
195 line
201 line
202 line
207 line
208 condition
209 line
";

fn trusted() -> (Arc<DebugSession>, Ui) {
    let s = shop();
    start_with(&s.dir, Some(s.project.clone()))
}

fn on(s: &Arc<DebugSession>, vm: &mut Vm) {
    s.bind_session(vm.session()).unwrap();
    attached(s);
    wait_for(s, W, |snap| snap.evaluation == EvalGate::On)
        .unwrap_or_else(|snap| panic!("evaluation not on: {:?}", snap.evaluation));
}

fn atom_or_text(t: &TermTree, n: NodeId) -> String {
    t.as_atom(n)
        .map(str::to_owned)
        .or_else(|| {
            t.as_binary(n)
                .map(|b| String::from_utf8_lossy(b).into_owned())
        })
        .unwrap_or_default()
}

/// The engine's table of `module` (`lines` of the lab), as the snapshot's text, and the
/// lines a macro generated.
fn table(vm: &mut Vm, module: &str) -> (String, Vec<(u32, String)>) {
    let st = vm.cmd(&format!("lines {module}"));
    let root = st.root();
    if let Some(e) = st.map_get(root, "lines_error") {
        panic!("lines {module}: {}", atom_or_text(&st, e));
    }
    let l = st.map_get(root, "lines").expect("lines");
    let mut out = String::new();
    let mut generated = Vec::new();
    for &e in st.list(l) {
        let line = st.as_int(st.map_get(e, "line").unwrap()).unwrap() as u32;
        let kind = atom_or_text(&st, st.map_get(e, "kind").unwrap());
        out.push_str(&format!("{line} {kind}"));
        if let Some(lb) = st.map_get(e, "label") {
            out.push(' ');
            out.push_str(&atom_or_text(&st, lb));
        }
        out.push('\n');
        if let Some(g) = st.map_get(e, "generated") {
            generated.push((line, atom_or_text(&st, st.map_get(g, "macro").unwrap())));
        }
    }
    (out, generated)
}

fn top_vars(p: &Paused) -> Vec<(String, String)> {
    let st = &p.stop;
    let top = &st.frames.frames[0];
    st.frames
        .vars_of(top)
        .iter()
        .filter(|v| v.stage.is_none())
        .map(|v| {
            (
                st.text.get(v.name).to_owned(),
                st.text.get(v.value).to_owned(),
            )
        })
        .collect()
}

/// The next stop of `prev`'s process at `line` (another stop than `prev`'s).
fn next_stop(s: &DebugSession, line: u32, prev: &Paused) -> Paused {
    let h = prev.handle;
    let snap = wait_for(s, W, |snap| {
        snap.paused(h).is_some_and(|p| {
            !Arc::ptr_eq(&p.stop, &prev.stop) && !p.resuming && p.stop.paused.line == Some(line)
        })
    })
    .unwrap_or_else(|snap| panic!("no next stop at {line}: {:?}", snap.state));
    snap.paused(h).unwrap().clone()
}

/// The top frame's function name.
fn function(p: &Paused) -> String {
    let st = &p.stop;
    st.text.get(st.frames.frames[0].mfa.function).to_owned()
}

/// The top frame's stage values: (stage, of, line, label, value).
fn stages(p: &Paused) -> Vec<(u16, u16, u32, String, String)> {
    let st = &p.stop;
    let top = &st.frames.frames[0];
    st.frames
        .vars_of(top)
        .iter()
        .filter_map(|v| {
            let s = v.stage?;
            Some((
                s.index,
                s.count,
                s.line.unwrap_or(0),
                st.text.get(s.label).to_owned(),
                st.text.get(v.value).to_owned(),
            ))
        })
        .collect()
}

fn set_armed(s: &DebugSession, line: u32) -> (Status, Option<u32>) {
    set(s, VARS, line);
    let r = resolved(s, VARS, line);
    assert!(r.0.is_armed(), "{VARS}:{line}: {r:?}");
    r
}

fn clear(s: &DebugSession, line: u32) {
    let f = source(VARS);
    s.clear_breakpoint(&f, line).unwrap();
    wait_for(s, W, |snap| snap.breakpoint_at(&f, line).is_none()).unwrap();
}

#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn line_fidelity_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("lines");
    let (s, _ui) = trusted();
    on(&s, &mut vm);

    // 1. The breakable-line tables.
    let t0 = std::time::Instant::now();
    let (vars, gen_vars) = table(&mut vm, "Shop.Stepping.Vars");
    let (lines, gen_lines) = table(&mut vm, "Shop.Stepping.Lines");
    eprintln!(
        "PERF lines tables of two modules: {:.1} ms",
        t0.elapsed().as_secs_f64() * 1e3
    );
    if vars != VARS_LINES || lines != LINES_LINES {
        panic!("tables differ:\nShop.Stepping.Vars:\n{vars}\nShop.Stepping.Lines:\n{lines}");
    }
    assert!(
        gen_vars.is_empty() && gen_lines.is_empty(),
        "{gen_vars:?} {gen_lines:?}"
    );
    // Code a macro generated: `use ShopWeb, :controller`'s functions are on line 2.
    let (_, generated) = table(&mut vm, "ShopWeb.ProductController");
    let pipeline = "Elixir.Phoenix.Controller.Pipeline";
    assert_eq!(generated, [(2, pipeline.to_owned())]);
    // The breakpoint there says so.
    set(&s, CONTROLLER, 2);
    let (st, at) = resolved(&s, CONTROLLER, 2);
    assert!(st.is_armed() && at == Some(2), "{st:?} {at:?}");
    let snap = s.snapshot();
    let b = snap.breakpoint_at(&source(CONTROLLER), 2).unwrap();
    assert_eq!(b.generated, Some((pipeline.into(), Some(2))));
    s.clear_breakpoint(&source(CONTROLLER), 2).unwrap();

    // 2. Stepping a four-stage pipeline: each stage's value as it returns.
    set_armed(&s, 152);
    vm.cmd("run Lines.stages [1, 2, 3, 4, 5]");
    let p = paused_at(&s, 152, None);
    assert!(stages(&p).is_empty(), "{:?}", stages(&p));
    assert_eq!(top_vars(&p), [("list".into(), "[1, 2, 3, 4, 5]".into())]);
    let h = p.handle;
    clear(&s, 152);
    let want = [
        (1, 4, 152, "Enum.map", "[3, 6, 9, 12, 15]"),
        (2, 4, 153, "Enum.filter", "[3, 9, 15]"),
        (3, 4, 154, "Enum.map", "[\"3\", \"9\", \"15\"]"),
        (4, 4, 155, "Enum.join", "\"3,9,15\""),
    ];
    for (i, line) in [153u32, 154, 155, 157].into_iter().enumerate() {
        s.step_over(h).unwrap();
        let p = paused_at(&s, line, None);
        assert_eq!(p.stop.paused.reason, StopReason::Step);
        let got = stages(&p);
        let want: Vec<_> = want[..=i]
            .iter()
            .map(|(a, b, c, d, e)| (*a, *b, *c, (*d).to_owned(), (*e).to_owned()))
            .collect();
        assert_eq!(got, want, "at line {line}");
        // The stages are shown after the variables, not as variables.
        let names: Vec<String> = top_vars(&p).into_iter().map(|v| v.0).collect();
        let want_names: &[&str] = if line == 157 {
            &["joined", "list"]
        } else {
            &["list"]
        };
        assert_eq!(names, want_names, "at line {line}");
    }
    s.resume(h).unwrap();
    gone(&s, h);

    // 3. Clause heads stop only when their clause is taken; `else` branches too.
    for (line, arg, other, var, value) in [
        (167u32, "4", "3", "n", "4"),    // case: `r when r == 1 ->`
        (179, "4", "200", "n", "4"),     // cond: `true ->`
        (187, "-1", "1", "n", "-1"),     // if: the `else` branch's body
        (194, "3", "4", "sign", ":pos"), // with … else: `_ ->` (in the else's own fn)
    ] {
        set_armed(&s, line);
        // Not taken: runs through.
        let n = runs(&vm);
        vm.cmd(&format!("run Lines.heads {other}"));
        wait_runs(&vm, n + 1);
        vm.cmd(&format!("run Lines.heads {arg}"));
        let p = paused_at(&s, line, None);
        assert_eq!(p.stop.paused.reason, StopReason::Breakpoint);
        let got = top_vars(&p)
            .into_iter()
            .find(|(k, _)| k == var)
            .map(|(_, v)| v);
        assert_eq!(
            got.as_deref(),
            Some(value),
            "line {line}: {:?}",
            top_vars(&p)
        );
        clear(&s, line);
        s.resume(p.handle).unwrap();
        gone(&s, p.handle);
    }

    // 4. A one-line `fn`: the call's line stops once, then once per element in the fn.
    set_armed(&s, 201);
    vm.cmd("run Lines.one_line [5, 6]");
    let p = paused_at(&s, 201, None);
    assert_eq!(function(&p), "one_line");
    s.resume(p.handle).unwrap();
    let mut in_fn = Vec::new();
    let mut prev = p;
    for _ in 0..2 {
        let q = next_stop(&s, 201, &prev);
        assert!(
            function(&q).starts_with("-one_line/1-fun-"),
            "{}",
            function(&q)
        );
        in_fn.push(top_vars(&q));
        s.resume(q.handle).unwrap();
        prev = q;
    }
    gone(&s, prev.handle);
    assert_eq!(
        in_fn,
        [
            vec![("x".to_owned(), "5".to_owned())],
            vec![("x".to_owned(), "6".to_owned())]
        ]
    );
    clear(&s, 201);

    // 5. A comprehension's filter and body.
    set_armed(&s, 209);
    vm.cmd("run Lines.comprehension 3");
    let mut bodies = Vec::new();
    let mut prev: Option<Paused> = None;
    for _ in 0..2 {
        let q = match &prev {
            None => paused_at(&s, 209, None),
            Some(p) => next_stop(&s, 209, p),
        };
        bodies.push(
            top_vars(&q)
                .into_iter()
                .find(|(k, _)| k == "i")
                .map(|(_, v)| v),
        );
        s.resume(q.handle).unwrap();
        prev = Some(q);
    }
    gone(&s, prev.unwrap().handle);
    assert_eq!(bodies, [Some("1".to_owned()), Some("3".to_owned())]);
    clear(&s, 209);
}

/// The lab's count of finished runs.
fn runs(vm: &Vm) -> usize {
    std::fs::read(&vm.status)
        .ok()
        .and_then(|b| TermTree::decode(&b).ok())
        .and_then(|t| {
            let l = t.map_get(t.root(), "results")?;
            Some(t.list(l).len())
        })
        .unwrap_or(0)
}

fn wait_runs(vm: &Vm, n: usize) {
    let deadline = std::time::Instant::now() + W;
    while runs(vm) < n {
        assert!(
            std::time::Instant::now() < deadline,
            "run {n} never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The fixture's own `mix test` with every project module instrumented first (the debug
/// copy with every breakable line, loaded in place of the disk code), and the compiler's
/// warnings of each module's debug copy with and without the line pass the same.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn phoenix_tests_pass_with_every_module_instrumented() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let e = env();
    let dir = tmp().join(format!("dbg06-tests-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&shop().dir, &dir);
    let _ = std::fs::remove_dir_all(dir.join("_build"));
    // The shop copy's deps (sources only; compiled again for the test env), not fetched
    // again.
    let deps = shop().dir.join("deps");
    let _ = std::fs::remove_dir_all(dir.join("deps"));
    #[cfg(unix)]
    std::os::unix::fs::symlink(&deps, dir.join("deps")).unwrap();
    #[cfg(not(unix))]
    copy_dir(&deps, &dir.join("deps"));
    let helper = e.dist.ebin().to_str().unwrap().to_owned();
    let th = dir.join("test/test_helper.exs");
    let original = std::fs::read_to_string(&th).unwrap();
    std::fs::write(&th, format!("{}\n{original}", prelude(&helper))).unwrap();
    let spec =
        e.tc.command(ide_mix::ToolKind::Mix)
            .unwrap()
            .args(["test"])
            .cwd(&dir)
            .env("MIX_ENV", "test")
            .env("HEX_OFFLINE", "1")
            .env("ERL_AFLAGS", "+D");
    let mut p = e.sup.spawn(&spec).unwrap();
    let out = read_all(&mut p);
    let exit = p.wait().unwrap();
    eprintln!("{out}");
    assert_eq!(exit, ide_proc::ExitInfo::Code(0), "mix test failed");
    let line = out
        .lines()
        .find(|l| l.starts_with("DBG06 instrumented"))
        .expect("the prelude's report");
    // `DBG06 instrumented <n> of <total>; failed []; warnings []`.
    assert!(line.contains("failed []"), "{line}");
    assert!(line.contains("warnings []"), "{line}");
    let n: usize = line.split(' ').nth(2).unwrap().parse().unwrap();
    assert!(n >= 10, "{line}");
    // `9 tests, 0 failures` (1.19) or `Result: 9 passed` (1.20).
    let summary = out
        .lines()
        .find(|l| l.contains(" tests, ") || l.starts_with("Result: "))
        .expect("the suite's summary");
    assert!(
        !summary.contains("fail") || summary.contains(" 0 failures"),
        "{summary}"
    );
    eprintln!("PERF instrumented suite: {line}; {summary}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Instruments every module of the `:shop` application before the suite runs.
fn prelude(helper: &str) -> String {
    format!(
        r#"# DBG-06 (lines_elixir.rs): every project module instrumented.
true = Code.prepend_path({helper:?})
{{:ok, _}} = Application.ensure_all_started(:shop)
mods = Application.spec(:shop, :modules) |> Enum.sort()
{{done, failed, warned}} =
  Enum.reduce(mods, {{0, [], []}}, fn m, {{d, f, w}} ->
    w =
      case {{:iridis_dbg_compile.debug_warnings(m, [:beam_debug_stack, :no_iridis_lines]),
             :iridis_dbg_compile.debug_warnings(m, [:beam_debug_stack])}} do
        {{{{:ok, a}}, {{:ok, a}}}} -> w
        {{{{:ok, _}}, {{:ok, _}}}} -> [m | w]
        _ -> w
      end

    case :iridis_dbg_compile.instrument(m, [:beam_debug_stack]) do
      {{:ok, _}} -> {{d + 1, f, w}}
      {{:error, :no_debug_info}} -> {{d, f, w}}
      {{:pending, _}} -> {{d, [{{m, :pending}} | f], w}}
      {{:error, why}} -> {{d, [{{m, why}} | f], w}}
    end
  end)
IO.puts("DBG06 instrumented #{{done}} of #{{length(mods)}}; failed #{{inspect(failed)}}; warnings #{{inspect(warned)}}")
"#
    )
}
