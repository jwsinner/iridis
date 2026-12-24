//! Project search and replace (ticket B-05): options, filters, dirty buffers, streaming,
//! cap, cancellation, replace preview and conflicts.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::path::PathBuf;

use common::TempDir;
use ide_doc::{DocStore, LoadedFile};
use ide_search::{
    CancelToken, Case, ConflictReason, Overlay, PathFilter, Preview, ProjectSearch, ReplacePlan,
    ReplaceTarget, SearchBatch, SearchOptions, SearchQuery, SearchSummary, Source,
};

/// (file, line, matched text) for every match, sorted.
type Hits = Vec<(u32, u32, String)>;

fn run(
    q: &SearchQuery,
    files: &[PathBuf],
    root: &std::path::Path,
    filter: Option<&PathFilter>,
    overlays: &[Overlay],
    options: SearchOptions,
) -> (Hits, Vec<SearchBatch>, SearchSummary) {
    let cq = q.compile().unwrap();
    let mut s = ProjectSearch::new(&cq, files)
        .root(root)
        .overlays(overlays)
        .options(options);
    if let Some(f) = filter {
        s = s.filter(f);
    }
    let mut batches = Vec::new();
    let summary = s.run(&CancelToken::new(), |b| batches.push(b));
    let mut hits = Vec::new();
    for b in &batches {
        for f in &b.files {
            let text = match f.source {
                Source::Disk { .. } => {
                    let raw = std::fs::read(&files[f.file as usize]).unwrap();
                    if raw.starts_with(b"\xEF\xBB\xBF") {
                        raw[3..].to_vec()
                    } else {
                        raw
                    }
                }
                Source::Buffer { .. } => overlays
                    .iter()
                    .find(|o| o.file == f.file)
                    .unwrap()
                    .rope
                    .to_string()
                    .into_bytes(),
            };
            for l in b.lines_of(f) {
                for m in b.submatches_of(l) {
                    let s = String::from_utf8_lossy(&text[m.range()]).into_owned();
                    hits.push((f.file, l.line, s));
                }
            }
        }
    }
    hits.sort();
    (hits, batches, summary)
}

fn project() -> (TempDir, Vec<PathBuf>) {
    let d = TempDir::new();
    let files = vec![
        d.write(
            "lib/a.ex",
            "defmodule A do\n  def foo, do: :Foo\n  # FOO food\nend\n",
        ),
        d.write(
            "lib/b.ex",
            "\u{feff}defmodule B do\n  def bar, do: foo()\nend\n",
        ),
        d.write("deps/x/lib/x.ex", "defmodule X do\n  def foo, do: 1\nend\n"),
        d.write("_build/dev/lib/y.ex", "foo\n"),
        d.write("priv/blob.bin", b"foo\x00\x01\x02 binary"),
        d.write(
            "test/a_test.exs",
            "test \"foo\" do\r\n  assert foo()\r\nend\r\n",
        ),
    ];
    (d, files)
}

fn one_thread() -> SearchOptions {
    SearchOptions {
        threads: 1,
        ..SearchOptions::default()
    }
}

#[test]
fn literal_regex_case_word() {
    let (d, files) = project();
    let f = PathFilter::default();
    let r = |q: SearchQuery| run(&q, &files, d.path(), Some(&f), &[], one_thread());
    let (h, _, s) = r(SearchQuery::literal("foo"));
    // Smart case: lowercase pattern ignores case. deps/, _build/ and the binary skipped.
    assert_eq!(
        h,
        [
            (0, 1, "Foo".into()),
            (0, 1, "foo".into()),
            (0, 2, "FOO".into()),
            (0, 2, "foo".into()),
            (1, 1, "foo".into()),
            (5, 0, "foo".into()),
            (5, 1, "foo".into()),
        ]
    );
    assert_eq!(s.skipped_binary, 1);
    assert_eq!(s.skipped_filtered, 2);
    assert_eq!((s.files_matched, s.matches), (3, 7));
    let (h, _, _) = r(SearchQuery::literal("Foo"));
    assert_eq!(h, [(0, 1, "Foo".into())]);
    let (h, _, _) = r(SearchQuery::literal("foo")
        .case(Case::Sensitive)
        .whole_word(true));
    assert_eq!(h.len(), 4);
    let (h, _, _) = r(SearchQuery::regex(r"def \w+,").case(Case::Insensitive));
    assert_eq!(h, [(0, 1, "def foo,".into()), (1, 1, "def bar,".into())]);
    let (h, _, _) = r(SearchQuery::regex(r"do$"));
    // `$` before CRLF too.
    assert_eq!(h.iter().filter(|x| x.0 == 5).count(), 1);
}

#[test]
fn deps_and_build_are_opt_in_and_globs_apply() {
    let (d, files) = project();
    let q = SearchQuery::literal("foo");
    let f = PathFilter::default().with_deps(true).with_build(true);
    let (h, _, _) = run(&q, &files, d.path(), Some(&f), &[], one_thread());
    assert!(h.iter().any(|x| x.0 == 2) && h.iter().any(|x| x.0 == 3));
    let f = PathFilter::new("lib", "b.ex").unwrap();
    let (h, _, _) = run(&q, &files, d.path(), Some(&f), &[], one_thread());
    assert!(h.iter().all(|x| x.0 == 0));
}

#[test]
fn bom_is_not_part_of_offsets() {
    let (d, files) = project();
    let cq = SearchQuery::literal("defmodule B").compile().unwrap();
    let mut got = None;
    ProjectSearch::new(&cq, &files)
        .root(d.path())
        .run(&CancelToken::new(), |b| {
            let l = b.lines[0];
            got = Some((l.offset, b.submatches_of(&l)[0], b.files[0].source));
        });
    let (offset, m, source) = got.unwrap();
    assert_eq!((offset, m.start, m.end), (0, 0, 11));
    let raw = std::fs::read(&files[1]).unwrap();
    assert_eq!(
        source,
        Source::Disk {
            len: raw.len() as u64,
            hash: ide_doc::content_hash(&raw)
        }
    );
}

#[test]
fn dirty_buffers_are_searched_instead_of_disk() {
    let (d, files) = project();
    let mut store = DocStore::new();
    let id = store.open(&files[0]).unwrap();
    let doc = store.get_mut(id).unwrap();
    doc.insert(0, "# needle in the buffer\n").unwrap();
    let snap = doc.snapshot();
    let overlays = [Overlay::from_snapshot(0, &snap)];
    let q = SearchQuery::literal("needle");
    let (h, b, _) = run(&q, &files, d.path(), None, &overlays, one_thread());
    assert_eq!(h, [(0, 0, "needle".into())]);
    assert_eq!(
        b[0].files[0].source,
        Source::Buffer {
            version: snap.version.get()
        }
    );
    // The disk copy no longer counts for that file: line numbers follow the buffer.
    let (h, _, _) = run(
        &SearchQuery::literal("def foo"),
        &files,
        d.path(),
        None,
        &overlays,
        one_thread(),
    );
    assert!(h.contains(&(0, 2, "def foo".into())));
}

#[test]
fn parallel_equals_single_threaded() {
    let d = TempDir::new();
    let files: Vec<PathBuf> = (0..300)
        .map(|i| {
            let body: String = (0..50)
                .map(|l| {
                    if (l * 7 + i) % 11 == 0 {
                        "  value = compute(x)\n"
                    } else {
                        "  other line\n"
                    }
                })
                .collect();
            d.write(&format!("lib/f{i}.ex"), body)
        })
        .collect();
    let q = SearchQuery::regex(r"comp\w+");
    let (a, _, sa) = run(&q, &files, d.path(), None, &[], one_thread());
    let (b, _, sb) = run(
        &q,
        &files,
        d.path(),
        None,
        &[],
        SearchOptions {
            threads: 4,
            ..SearchOptions::default()
        },
    );
    assert_eq!(a, b);
    assert_eq!(sa, sb);
    assert!(!a.is_empty());
}

#[test]
fn cap_truncates_exactly_and_says_so() {
    let d = TempDir::new();
    let files: Vec<PathBuf> = (0..20)
        .map(|i| d.write(&format!("f{i}.txt"), "x x x x x\n".repeat(10)))
        .collect();
    for threads in [1, 4] {
        let opts = SearchOptions {
            max_matches: 123,
            threads,
            ..SearchOptions::default()
        };
        let (h, _, s) = run(
            &SearchQuery::literal("x"),
            &files,
            d.path(),
            None,
            &[],
            opts,
        );
        assert_eq!(h.len(), 123);
        assert_eq!(s.matches, 123);
        assert!(s.truncated);
    }
    let (_, _, s) = run(
        &SearchQuery::literal("x"),
        &files,
        d.path(),
        None,
        &[],
        one_thread(),
    );
    assert!(!s.truncated);
    assert_eq!(s.matches, 1_000);
}

#[test]
fn cancellation_stops_the_search() {
    let d = TempDir::new();
    let files: Vec<PathBuf> = (0..200)
        .map(|i| d.write(&format!("f{i}.txt"), "hit\n"))
        .collect();
    let cq = SearchQuery::literal("hit").compile().unwrap();
    let cancel = CancelToken::new();
    let mut batches = 0;
    let opts = SearchOptions {
        threads: 1,
        batch_lines: 1,
        ..SearchOptions::default()
    };
    let s = ProjectSearch::new(&cq, &files)
        .options(opts)
        .run(&cancel, |_| {
            batches += 1;
            if batches == 3 {
                cancel.cancel();
            }
        });
    assert!(s.cancelled);
    assert!(s.files_searched < 10, "{s:?}");
    // Cancelled before it starts: nothing searched (multi-threaded path).
    let c2 = CancelToken::new();
    c2.cancel();
    let s = ProjectSearch::new(&cq, &files).run(&c2, |_| panic!("no batches"));
    assert!(s.cancelled && s.files_searched == 0);
}

fn targets(batches: &[SearchBatch]) -> Vec<ReplaceTarget> {
    let mut t: Vec<ReplaceTarget> = batches
        .iter()
        .flat_map(|b| {
            b.files.iter().map(|f| ReplaceTarget {
                file: f.file,
                source: f.source,
            })
        })
        .collect();
    t.sort_by_key(|t| t.file);
    t
}

#[test]
fn replace_preview_equals_applied_result() {
    let (d, files) = project();
    let q = SearchQuery::regex(r"def (\w+)");
    let f = PathFilter::default();
    let (_, batches, _) = run(&q, &files, d.path(), Some(&f), &[], one_thread());
    let cq = q.compile().unwrap();
    let mut plan = ReplacePlan::new(&cq, "defp ${1}_impl", &files, &targets(&batches), &[]);
    assert!(plan.conflicts.is_empty());
    assert_eq!(plan.files.len(), 2);
    assert_eq!(plan.edit_count(), 2);

    // Preview lines equal the lines of the new text.
    let mut pv = Preview::default();
    for fp in &plan.files {
        fp.preview_into(&mut pv);
        let new = String::from_utf8(fp.new_text()).unwrap();
        let new_lines: Vec<&str> = new.lines().collect();
        for l in &pv.lines {
            let after = std::str::from_utf8(pv.text(l.after)).unwrap();
            assert_eq!(after, new_lines[l.line as usize]);
            let before = std::str::from_utf8(pv.text(l.before)).unwrap();
            assert!(before.contains("def "));
            assert!(after.contains("_impl"));
            let ins = pv.ranges(l.inserted)[0];
            assert!(after[ins.range()].starts_with("defp "));
        }
        // Applying the edits as one ide-doc transaction gives the same text (B-02 path).
        let mut store = DocStore::new();
        let id = store.create(std::str::from_utf8(fp.original()).unwrap());
        let doc = store.get_mut(id).unwrap();
        let mut tx = doc.transaction().unwrap();
        for e in fp.edits().iter().rev().filter(|e| e.enabled) {
            tx.replace(e.range.range(), fp.replacement_str(e).unwrap())
                .unwrap();
        }
        tx.commit();
        assert_eq!(doc.text_string(), new);
        doc.undo().unwrap();
        assert_eq!(
            doc.text_string().as_bytes(),
            fp.original(),
            "one undo group per file"
        );
    }

    // Untick one edit, apply both files to disk; the BOM survives.
    let b = plan.files.iter_mut().find(|p| p.file == 1).unwrap();
    b.set_enabled(0, false);
    for fp in &plan.files {
        fp.apply_to_disk(&files[fp.file as usize]).unwrap();
    }
    let a = std::fs::read_to_string(&files[0]).unwrap();
    assert!(a.contains("defp foo_impl, do: :Foo"));
    let braw = std::fs::read(&files[1]).unwrap();
    assert!(braw.starts_with(b"\xEF\xBB\xBF"));
    assert!(String::from_utf8_lossy(&braw).contains("def bar"));
}

#[test]
fn literal_replace_is_verbatim_and_case_insensitive_matches_all() {
    let (d, files) = project();
    let q = SearchQuery::literal("foo");
    let (_, batches, _) = run(&q, &files[..1], d.path(), None, &[], one_thread());
    let plan = ReplacePlan::new(
        &q.compile().unwrap(),
        "$1bar",
        &files[..1],
        &targets(&batches),
        &[],
    );
    let new = String::from_utf8(plan.files[0].new_text()).unwrap();
    assert_eq!(
        new,
        "defmodule A do\n  def $1bar, do: :$1bar\n  # $1bar $1bard\nend\n"
    );
}

/// JB-14 (ADR 1112): a replacement with line breaks keeps each file's line ending: CRLF in
/// a CRLF file, LF in an LF file, never mixed.
#[test]
fn a_multi_line_replacement_takes_each_files_line_ending() {
    let d = TempDir::new();
    let crlf = d.path().join("crlf.ex");
    let lf = d.path().join("lf.ex");
    std::fs::write(&crlf, "defmodule A do\r\n  foo()\r\nend\r\n").unwrap();
    std::fs::write(&lf, "defmodule B do\n  foo()\nend\n").unwrap();
    let files = [crlf.clone(), lf.clone()];
    let q = SearchQuery::literal("foo()");
    let (_, batches, _) = run(&q, &files, d.path(), None, &[], one_thread());
    for with in ["a()\n  b()", "a()\r\n  b()"] {
        let plan = ReplacePlan::new(&q.compile().unwrap(), with, &files, &targets(&batches), &[]);
        assert!(plan.conflicts.is_empty());
        let text = |i: u32| {
            let fp = plan.files.iter().find(|p| p.file == i).unwrap();
            String::from_utf8(fp.new_text()).unwrap()
        };
        assert_eq!(
            text(0),
            "defmodule A do\r\n  a()\r\n  b()\r\nend\r\n",
            "{with:?}"
        );
        assert_eq!(text(1), "defmodule B do\n  a()\n  b()\nend\n", "{with:?}");
    }
}

#[test]
fn replace_refuses_files_changed_since_the_search() {
    let (d, files) = project();
    let q = SearchQuery::literal("foo");
    let f = PathFilter::default();
    let (_, batches, _) = run(&q, &files, d.path(), Some(&f), &[], one_thread());
    let t = targets(&batches);
    // Changed between search and plan.
    std::fs::write(&files[0], "changed foo\n").unwrap();
    let cq = q.compile().unwrap();
    let plan = ReplacePlan::new(&cq, "x", &files, &t, &[]);
    assert_eq!(plan.conflicts.len(), 1);
    assert_eq!(plan.conflicts[0].file, 0);
    assert_eq!(plan.conflicts[0].reason, ConflictReason::ChangedOnDisk);
    // Changed between plan and apply.
    let fp = plan.files.iter().find(|p| p.file == 1).unwrap();
    std::fs::write(&files[1], "also changed\n").unwrap();
    let err = fp.apply_to_disk(&files[1]).unwrap_err();
    assert_eq!(err.reason, ConflictReason::ChangedOnDisk);
    assert_eq!(
        std::fs::read_to_string(&files[1]).unwrap(),
        "also changed\n"
    );
    // Deleted.
    let fp = plan.files.iter().find(|p| p.file == 5).unwrap();
    std::fs::remove_file(&files[5]).unwrap();
    assert_eq!(
        fp.apply_to_disk(&files[5]).unwrap_err().reason,
        ConflictReason::Deleted
    );
}

#[test]
fn replace_in_buffers_checks_the_version() {
    let (d, files) = project();
    let mut store = DocStore::new();
    let id = store.open_file(LoadedFile::read(&files[0]).unwrap());
    let doc = store.get_mut(id).unwrap();
    doc.insert(0, "# foo\n").unwrap();
    let snap = doc.snapshot();
    let overlays = [Overlay::from_snapshot(0, &snap)];
    let q = SearchQuery::literal("foo");
    let (_, batches, _) = run(&q, &files[..1], d.path(), None, &overlays, one_thread());
    let t = targets(&batches);
    let cq = q.compile().unwrap();
    let plan = ReplacePlan::new(&cq, "bar", &files[..1], &t, &overlays);
    let fp = &plan.files[0];
    assert!(fp.check_buffer(snap.version.get(), b"").is_ok());
    assert_eq!(
        fp.apply_to_disk(&files[0]).unwrap_err().reason,
        ConflictReason::WrongSource
    );
    // The user typed after the search: the plan for that buffer is refused.
    doc.insert(0, "x").unwrap();
    let later = [Overlay::from_snapshot(0, &doc.snapshot())];
    let plan = ReplacePlan::new(&cq, "bar", &files[..1], &t, &later);
    assert!(matches!(
        plan.conflicts[0].reason,
        ConflictReason::BufferChanged { expected, found: Some(f) } if expected == snap.version.get() && f > expected
    ));
}

/// Plans replacing `foo` with `with` in `file` (one file, searched from disk).
#[cfg(unix)]
fn plan_one(d: &TempDir, file: &std::path::Path, with: &str) -> ReplacePlan {
    let q = SearchQuery::literal("foo");
    let files = [file.to_path_buf()];
    let (_, batches, _) = run(&q, &files, d.path(), None, &[], one_thread());
    let plan = ReplacePlan::new(&q.compile().unwrap(), with, &files, &targets(&batches), &[]);
    assert!(plan.conflicts.is_empty());
    plan
}

/// VSC-02 / JB-01 for Replace in Files: a closed file has no buffer to recover from, so a
/// write that cannot finish (RLIMIT_FSIZE standing in for a full disk) must leave it whole.
#[cfg(unix)]
#[test]
fn replace_on_a_full_disk_keeps_the_closed_file() {
    ide_write::fault::in_child("replace_on_a_full_disk_keeps_the_closed_file", || {
        let d = TempDir::new();
        let original = "x = :foo\n".repeat(6_000);
        let p = d.write("lib/big.ex", &original);
        let plan = plan_one(&d, &p, "a_longer_name");
        ide_write::fault::limit_file_size(32_768);
        let err = plan.files[0].apply_to_disk(&p).unwrap_err();
        assert_eq!(
            err.reason,
            ConflictReason::Io(std::io::ErrorKind::FileTooLarge)
        );
        let now = std::fs::read(&p).unwrap();
        assert!(
            now == original.as_bytes(),
            "the file is now {} bytes",
            now.len()
        );
        assert_eq!(std::fs::read_dir(d.path().join("lib")).unwrap().count(), 1);
    });
}

/// VSC-03 / JB-08: a symlinked file is replaced through its link; the link stays.
#[cfg(unix)]
#[test]
fn replace_through_a_symlink_keeps_the_link() {
    let d = TempDir::new();
    let real = d.write("shared/config.exs", "config :foo\n");
    let link = d.path().join("config.exs");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let plan = plan_one(&d, &link, "bar");
    plan.files[0].apply_to_disk(&link).unwrap();
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "config :bar\n");
}

/// JB-15: a write-protected file is refused, not replaced.
#[cfg(unix)]
#[test]
fn replace_refuses_a_read_only_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = TempDir::new();
    let p = d.write("lib/ro.ex", "foo\n");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o444)).unwrap();
    let plan = plan_one(&d, &p, "bar");
    let r = plan.files[0].apply_to_disk(&p);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "foo\n");
    assert_eq!(r.unwrap_err().reason, ConflictReason::ReadOnly);
}

/// VSC-20: a UTF-16 text file is counted as skipped (binary), a file deleted since the
/// listing is counted as unreadable, and a file under a path longer than 260 characters
/// is searched like any other. None of them stops the search.
#[test]
fn utf16_deleted_and_very_long_paths_are_counted_or_found() {
    let d = TempDir::new();
    let mut utf16 = vec![0xFF, 0xFE];
    for u in "foo bar\n".encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    let deep: String = (0..12)
        .map(|i| format!("segment_{i:02}_padding_x/"))
        .collect();
    let deep = format!("{deep}deep.ex");
    assert!(d.path().join(&deep).as_os_str().len() > 260);
    let files = vec![
        d.write("lib/a.ex", "foo\n"),
        d.write("priv/utf16.txt", &utf16),
        d.write("lib/gone.ex", "foo\n"),
        d.write(&deep, "x = foo\n"),
    ];
    std::fs::remove_file(&files[2]).unwrap();
    let (h, _, s) = run(
        &SearchQuery::literal("foo"),
        &files,
        d.path(),
        Some(&PathFilter::default()),
        &[],
        one_thread(),
    );
    assert_eq!(h, [(0, 0, "foo".into()), (3, 0, "foo".into())]);
    assert_eq!(s.skipped_binary, 1);
    assert_eq!(s.error_count, 1);
    assert_eq!(s.errors, [(2, std::io::ErrorKind::NotFound)]);
    assert_eq!((s.files_searched, s.files_matched), (2, 2));
}
