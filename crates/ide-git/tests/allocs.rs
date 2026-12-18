//! Allocation discipline for the keystroke path (tickets §3.4): once its buffers have
//! grown, updating change markers after an edit allocates nothing.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

#[path = "common/markers_fixture.rs"]
mod markers_fixture;

use ide_perf::assert_allocs;
use markers_fixture::*;

#[global_allocator]
static ALLOC: ide_perf::alloc::CountingAlloc = ide_perf::alloc::CountingAlloc::system();

#[test]
fn marker_updates_allocate_nothing() {
    let (_base, mut rope, mut m) = setup();
    let row = quiet_row(&m);
    let at = mid_row(&rope, row);
    // Warm up: the rope's leaf split, the row and hunk tables' spare capacity, the diff
    // buffers.
    for _ in 0..3 {
        edit(&mut m, &mut rope, at, at, "w\n");
        edit(&mut m, &mut rope, at, at + 2, "");
    }
    edit(&mut m, &mut rope, at, at, "w");
    let mut pos = at + 1;
    // The rope's own edits are measured by ide-doc; here only the marker update.
    for _ in 0..20 {
        let old = rope.len();
        rope.insert(pos, "x");
        assert_allocs!(0, || m
            .update(&rope, ide_git::ByteChange::from_edits(old, [(pos, pos, 1)])));
        pos += 1;
    }
    let old = rope.len();
    rope.insert(pos, "\n");
    assert_allocs!(0, || m
        .update(&rope, ide_git::ByteChange::from_edits(old, [(pos, pos, 1)])));
    let old = rope.len();
    rope.remove(pos..pos + 1);
    assert_allocs!(0, || m.update(
        &rope,
        ide_git::ByteChange::from_edits(old, [(pos, pos + 1, 0)])
    ));
    // Painting the visible rows.
    let n = assert_allocs!(0, || m.markers(0..m.rows()).count());
    assert!(n >= 20, "{n}");
}
