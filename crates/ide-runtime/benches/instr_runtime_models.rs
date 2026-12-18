//! Instruction counts for the Phase E host models (Callgrind via gungraun; run with
//! `cargo xtask bench instr --package ide-runtime`): decoding and applying a 2,000-row
//! process list (full and incremental), a 500-child supervisor expansion, and building and
//! rendering a bounded state view. Payloads are built in setup with the helper's wire
//! shapes (`docs/protocol/runtime-helper.md`); results: `docs/perf/e-runtime.md`.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_runtime::helper::inspect::TermView;
use ide_runtime::helper::model::{ProcessTable, SupervisionTree, TreeNodeId};
use ide_runtime::helper::term::EtfWriter;
use ide_runtime::helper::{
    Application, Applications, Children, ChildrenUpdate, OwnedPid, ProcessList, StateSnapshot,
};

const NODE: &str = "nonode@nohost";

/// A PROCESSES answer with `rows` rows (id from 100, reductions `reds + id`), optionally
/// incremental (`(from, base, same)`).
fn processes(ids: std::ops::Range<u32>, reds: i64, delta: Option<(u64, u64, u64)>) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(if delta.is_some() { 8 } else { 3 });
    w.atom("rows").list(ids.len() as u32);
    for id in ids.clone() {
        w.tuple(14);
        w.pid(NODE, id, 0, 1);
        if id % 10 == 0 {
            let mut name = String::from("Elixir.OtpLab.Named");
            name.push(char::from(b'A' + (id % 26) as u8));
            w.atom(&name);
        } else {
            w.atom("undefined");
        }
        w.tuple(3).atom("gen_server").atom("loop").int(7);
        w.tuple(3).atom("Elixir.OtpLab.Worker").atom("init").int(1);
        w.atom("waiting")
            .int(0)
            .int(2_000)
            .int(reds + i64::from(id))
            .int(1);
        w.list(1).pid(NODE, 99, 0, 1).nil();
        w.int(0).list(0);
        w.pid(NODE, 99, 0, 1).atom("gen_server");
    }
    if !ids.is_empty() {
        w.nil();
    }
    w.atom("total").int(10_100);
    w.atom("omitted").int(10_100 - ids.len() as i64);
    if let Some((from, base, same)) = delta {
        w.atom("delta").atom("true");
        w.atom("from").int(from as i64);
        w.atom("base").int(base as i64);
        w.atom("same").int(same as i64);
        w.atom("gone").list(0);
    }
    w.finish()
}

fn decode_2000() -> Vec<u8> {
    processes(100..2_100, 1_000, None)
}

#[library_benchmark]
#[bench::rows_2000(setup = decode_2000)]
fn processes_decode(payload: Vec<u8>) -> usize {
    let l = ProcessList::decode(black_box(&payload)).unwrap();
    black_box(l.rows.len())
}

fn apply_full_setup() -> (ProcessTable, ProcessList) {
    let mut l = ProcessList::decode(&decode_2000()).unwrap();
    l.base = 1;
    (ProcessTable::new(0), l)
}

/// A table holding 2,000 rows (base 1) and a delta with 20 changed rows (base 2).
fn apply_delta_setup() -> (ProcessTable, ProcessList) {
    let (mut t, l) = apply_full_setup();
    t.apply(&l).unwrap();
    let d = ProcessList::decode(&processes(1_000..1_020, 5_000, Some((1, 2, 1_980)))).unwrap();
    (t, d)
}

#[library_benchmark]
#[bench::full_2000(setup = apply_full_setup)]
#[bench::delta_20_of_2000(setup = apply_delta_setup)]
fn processes_apply(input: (ProcessTable, ProcessList)) -> usize {
    let (mut t, l) = input;
    let s = t.apply(black_box(&l)).unwrap();
    black_box(s.received as usize + t.rows().len())
}

fn apps() -> Applications {
    Applications {
        apps: vec![Application {
            name: "otp_lab".into(),
            description: String::new(),
            vsn: "0.1.0".into(),
            top_supervisor: Some(OwnedPid {
                node: NODE.into(),
                id: 1,
                serial: 0,
                creation: 1,
            }),
            top_name: Some("Elixir.OtpLab.WorkerSup".into()),
        }],
        omitted: 0,
    }
}

/// A CHILDREN answer for a dynamic supervisor: 500 shown of 10,000.
fn children_500(first_pid: u32) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(5).atom("children").list(500);
    for i in 0..500 {
        w.tuple(6);
        w.atom("undefined");
        w.pid(NODE, first_pid + i, 0, 1);
        w.atom("worker");
        w.list(1).atom("Elixir.OtpLab.Worker").nil();
        w.atom("undefined").atom("false");
    }
    w.nil();
    w.atom("total").int(10_000);
    w.atom("omitted").int(9_500);
    w.atom("stamp").int(77);
    w.atom("pid").pid(NODE, 1, 0, 1);
    w.finish()
}

/// A tree whose top supervisor is planned for expansion, the node to apply to, and the
/// answer's bytes. `listed`: the tree already holds the same 500 children (a refresh where
/// half of them restarted).
fn tree_setup(listed: bool) -> (SupervisionTree, TreeNodeId, Vec<u8>) {
    let mut t = SupervisionTree::new();
    t.begin_refresh();
    t.apply_applications(&apps());
    let top = t.top_supervisor("otp_lab").unwrap();
    t.expand(top);
    if listed {
        let c = Children::decode(&children_500(1_000)).unwrap();
        t.apply_children(top, Ok(ChildrenUpdate::Changed(c)));
        t.begin_refresh();
        t.apply_applications(&apps());
    }
    let node = t.plan()[0].node;
    (t, node, children_500(if listed { 1_250 } else { 1_000 }))
}

fn tree_new() -> (SupervisionTree, TreeNodeId, Vec<u8>) {
    tree_setup(false)
}

fn tree_changed() -> (SupervisionTree, TreeNodeId, Vec<u8>) {
    tree_setup(true)
}

#[library_benchmark]
#[bench::first_500(setup = tree_new)]
#[bench::half_replaced_500(setup = tree_changed)]
fn children_decode_apply(input: (SupervisionTree, TreeNodeId, Vec<u8>)) -> usize {
    let (mut t, node, payload) = input;
    let c = Children::decode(black_box(&payload)).unwrap();
    t.apply_children(node, Ok(ChildrenUpdate::Changed(c)));
    black_box(t.len())
}

/// A STATE answer shaped like `OtpLab.Big` under the default bounds: 100 of 5,000 list
/// elements, 100 of 300 row maps (each with a 50-element list), a 4 KiB binary prefix.
fn big_state() -> StateSnapshot {
    let mut w = EtfWriter::new();
    w.map(9);
    w.atom("pid").pid(NODE, 5, 0, 1);
    w.atom("behaviour").atom("gen_server");
    w.atom("module").atom("Elixir.OtpLab.Big");
    w.atom("state");
    w.map(3);
    w.atom("list").list(100);
    for i in 0..100 {
        w.int(i);
    }
    w.nil();
    w.atom("rows").list(100);
    for i in 0..100 {
        w.map(3)
            .atom("id")
            .int(i)
            .atom("name")
            .binary(b"row 1")
            .atom("tags")
            .list(50);
        for j in 0..50 {
            w.int(j);
        }
        w.nil();
    }
    w.nil();
    w.atom("blob").binary(&[b'x'; 4096]);
    w.atom("truncated").atom("true");
    w.atom("masked").int(0);
    w.atom("memory").int(2_000_000);
    w.atom("elapsed_us").int(900);
    w.atom("remaining").int(0);
    StateSnapshot::decode(&w.finish()).unwrap()
}

#[library_benchmark]
#[bench::big_state(setup = big_state)]
fn state_view_build_and_render(snap: StateSnapshot) -> usize {
    let mut v = TermView::new(snap);
    // Expand everything ("expand all"), then render each row.
    v.expand_all();
    let mut out = String::with_capacity(256);
    let mut bytes = 0;
    for i in 0..v.rows().len() {
        out.clear();
        v.write_row(i, &mut out);
        bytes += out.len();
    }
    black_box(bytes)
}

library_benchmark_group!(
    name = runtime_models;
    benchmarks = processes_decode, processes_apply, children_decode_apply,
        state_view_build_and_render
);

main!(library_benchmark_groups = runtime_models);
