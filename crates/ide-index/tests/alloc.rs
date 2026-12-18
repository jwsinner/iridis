//! Allocation discipline (tickets §3.4): counts heap allocations during steady-state
//! reparse, extraction, highlighting and cold scanning.
//!
//! Two counters: Rust's global allocator (our code) and tree-sitter's C allocator, installed
//! through `tree_sitter::set_allocator` before any other tree-sitter call. Only the thread
//! that runs the measurement is counted.
//!
//! This file holds a single test so the C allocator is installed before any parser exists.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ffi::c_void;

use ide_index::{HighlightSpan, Highlighter, ParsedFile, Scanner, testgen};

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static RUST_ALLOCS: Cell<u64> = const { Cell::new(0) };
    static C_ALLOCS: Cell<u64> = const { Cell::new(0) };
}

fn bump(c: &'static std::thread::LocalKey<Cell<u64>>) {
    // `try_with`: thread-locals may be gone during thread teardown.
    let on = COUNTING.try_with(|f| f.get()).unwrap_or(false);
    if on {
        let _ = c.try_with(|n| n.set(n.get() + 1));
    }
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        bump(&RUST_ALLOCS);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        bump(&RUST_ALLOCS);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, size: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}

unsafe extern "C" fn ts_malloc(size: usize) -> *mut c_void {
    bump(&C_ALLOCS);
    unsafe { malloc(size) }
}
unsafe extern "C" fn ts_calloc(n: usize, size: usize) -> *mut c_void {
    bump(&C_ALLOCS);
    unsafe { calloc(n, size) }
}
unsafe extern "C" fn ts_realloc(p: *mut c_void, size: usize) -> *mut c_void {
    bump(&C_ALLOCS);
    unsafe { realloc(p, size) }
}
unsafe extern "C" fn ts_free(p: *mut c_void) {
    unsafe { free(p) }
}

/// Runs `f` `n` times after a warm-up and returns (rust allocs, C allocs) per call.
fn measure(n: u64, mut f: impl FnMut()) -> (f64, f64) {
    for _ in 0..10 {
        f();
    }
    RUST_ALLOCS.with(|c| c.set(0));
    C_ALLOCS.with(|c| c.set(0));
    COUNTING.with(|c| c.set(true));
    for _ in 0..n {
        f();
    }
    COUNTING.with(|c| c.set(false));
    (
        RUST_ALLOCS.with(|c| c.get()) as f64 / n as f64,
        C_ALLOCS.with(|c| c.get()) as f64 / n as f64,
    )
}

#[test]
fn steady_state_allocations() {
    // SAFETY: called once, before any tree-sitter object exists in this process (this test
    // binary contains only this test); the four functions are the C runtime's family.
    unsafe {
        tree_sitter::set_allocator(Some(tree_sitter::Allocator {
            malloc: ts_malloc,
            calloc: ts_calloc,
            realloc: ts_realloc,
            free: ts_free,
        }));
    }

    let text = testgen::large_file(3_000);
    let at = {
        let from = text[..text.len() / 2].rfind("    |> map(").unwrap();
        from + "    |> ma".len()
    };

    // Typing: insert and delete one character, reparse + re-extract each time.
    let mut f = ParsedFile::new(text.clone());
    let mut ins = false;
    let (edit_rust, edit_c) = measure(200, || {
        if ins {
            f.edit(at, at + 1, "");
        } else {
            f.edit(at, at, "x");
        }
        ins = !ins;
    });

    // The same keystroke in a 50k-line file: tree-sitter reuses unchanged subtrees, so its
    // allocations grow far slower than the file.
    let big = testgen::large_file(50_000);
    let big_at = {
        let from = big[..big.len() / 2].rfind("    |> map(").unwrap();
        from + "    |> ma".len()
    };
    let mut fb = ParsedFile::new(big);
    let mut ins_b = false;
    let (big_rust, big_c) = measure(50, || {
        if ins_b {
            fb.edit(big_at, big_at + 1, "");
        } else {
            fb.edit(big_at, big_at, "x");
        }
        ins_b = !ins_b;
    });
    drop(fb);

    // Re-extraction of an unchanged tree.
    let (ex_rust, ex_c) = measure(200, || f.bench_reextract());

    // Reparse of an unchanged text (no edit): tree-sitter reuses the whole tree.
    let (rp_rust, rp_c) = measure(200, || f.edit_many(&[]));

    // Highlighting a 60-line window.
    let mut h = Highlighter::new();
    let mut spans: Vec<HighlightSpan> = Vec::new();
    let l0 = f.lines().line_count() as u32 / 2;
    let r0 = f.lines().line_start(l0).unwrap() as usize;
    let r1 = f.lines().line_start(l0 + 60).unwrap() as usize;
    let (hl_rust, hl_c) = measure(200, || h.highlight(&f, r0..r1, &mut spans));

    // Highlighting a window containing `~H` templates (HEEx trees cached per version).
    let heex_src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/parse/heex_component.ex"),
    )
    .unwrap();
    let hf = ParsedFile::new(heex_src);
    let hlen = hf.text().len();
    let (hx_rust, hx_c) = measure(200, || h.highlight(&hf, 0..hlen, &mut spans));
    assert!(
        spans
            .iter()
            .any(|s| s.kind == ide_index::HighlightKind::Tag)
    );

    // Cold scanner (A-10b): a warmed scanner over a varied set of files (fixtures with
    // heredocs, sigils, interpolation, `~H`, invalid code, mix.exs, plus the generated
    // file) allocates nothing per file: token, line and frame buffers are reused.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let mut texts: Vec<Vec<u8>> = ide_index::list_sources(&root, true)
        .unwrap()
        .into_iter()
        .map(|(p, _)| std::fs::read(p).unwrap())
        .collect();
    texts.push(testgen::large_file(3_000).into_bytes());
    assert!(texts.len() > 20, "fixture set too small: {}", texts.len());
    let mut scanner = Scanner::new();
    let mut found = 0usize;
    let (scan_rust, scan_c) = measure(20, || {
        for t in &texts {
            found += scanner.scan(t).functions.len();
        }
    });
    assert!(found > 0);
    let scan_rust = scan_rust / texts.len() as f64;

    println!("allocations per call (rust / tree-sitter C):");
    println!("  cold scanner, per file:            {scan_rust:.2} / {scan_c:.2}");
    println!("  edit (1 char) + reparse + extract: {edit_rust:.2} / {edit_c:.2}");
    println!("  same edit, 50k-line file:          {big_rust:.2} / {big_c:.2}");
    println!("  extract only (unchanged tree):     {ex_rust:.2} / {ex_c:.2}");
    println!("  reparse, no edit:                  {rp_rust:.2} / {rp_c:.2}");
    println!("  highlight 60 lines:                {hl_rust:.2} / {hl_c:.2}");
    println!("  highlight file with ~H templates:  {hx_rust:.2} / {hx_c:.2}");

    // Our code allocates nothing in steady state.
    assert_eq!(edit_rust, 0.0, "Rust allocations on edit");
    assert_eq!(big_rust, 0.0, "Rust allocations on edit (50k lines)");
    assert_eq!(ex_rust, 0.0, "Rust allocations on extract");
    assert_eq!(rp_rust, 0.0, "Rust allocations on no-op reparse");
    assert_eq!(hl_rust, 0.0, "Rust allocations on highlight");
    assert_eq!(hx_rust, 0.0, "Rust allocations on HEEx highlight");
    assert_eq!(hx_c, 0.0, "HEEx trees must be cached between frames");
    assert_eq!(
        scan_rust, 0.0,
        "Rust allocations per file in the cold scanner"
    );
    assert_eq!(scan_c, 0.0, "the cold scanner must not touch tree-sitter");
    // tree-sitter's own allocations are bounded (measured; see docs/perf/a-10-index.md).
    // Ceilings are 2x the measured values so regressions are caught.
    assert!(edit_c <= 800.0, "tree-sitter allocations on edit: {edit_c}");
    // Measured 1238 at 50k lines vs 369 at 3k lines: sublinear in file size (16x bytes, 3.4x
    // allocations), from re-reducing the top-level `source` repetition after the edit.
    assert!(
        big_c <= 2600.0,
        "tree-sitter allocations on edit (50k lines): {big_c}"
    );
    assert!(ex_c <= 4.0, "tree-sitter allocations on extract: {ex_c}");
    assert_eq!(rp_c, 0.0, "a no-op edit must not reparse");
    assert!(hl_c <= 16.0, "tree-sitter allocations on highlight: {hl_c}");
}
