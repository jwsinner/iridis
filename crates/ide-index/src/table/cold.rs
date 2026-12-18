//! Parallel shard merge for the cold index (ADR 0072).
//!
//! Each worker of [`crate::index_workspace`] fills its own shard table (own interner, rows
//! with global file IDs). Instead of merging the shards serially (re-interning ~15k names,
//! then sorting ~13k strings and ~17k rows: ~5 ms on the stdlib corpus), the workers merge
//! in parallel, in three phases separated by a barrier:
//!
//! 1. Each worker sorts its shard: names in string order with a 16-byte big-endian prefix
//!    key, rows by (module, name, arity, file, line) local rank.
//! 2. The name space is cut into one prefix range per worker (quantiles of a key sample all
//!    workers compute identically). Worker `p` k-way merges the shards' names in range `p`,
//!    deduplicates, and records each shard name's slot as `(p, index)` in that shard's
//!    atomic remap array.
//! 3. Worker `p` takes the rows whose *module* falls in range `p` (a contiguous run in every
//!    sorted shard), remaps their names to global IDs (`offset[p'] + index`) and merges them.
//!
//! The calling thread then only concatenates: names (already in string order, so a name's
//! ID is its rank) and rows (already in final order). Output is independent of how files
//! were distributed over workers.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use super::{Candidate, FileInfo, SymbolTable};
use crate::intern::{Interner, NameId, hash};

/// Name slots per partition are packed as `partition << SHIFT | index`.
const SHIFT: u32 = 24;
const INDEX_MASK: u32 = (1 << SHIFT) - 1;
/// Key sample stride for the partition bounds.
const SAMPLE: usize = 8;

/// First 16 bytes, big-endian, zero-padded: orders like the string (ties need the string).
#[inline]
fn prefix(s: &str) -> u128 {
    let mut k = [0u8; 16];
    let b = s.as_bytes();
    let n = b.len().min(16);
    k[..n].copy_from_slice(&b[..n]);
    u128::from_be_bytes(k)
}

/// A worker's shard, sorted.
struct Shard {
    table: SymbolTable,
    /// `(prefix, local id)` in string order.
    keys: Vec<(u128, u32)>,
    /// Local id → packed `(partition, index)` (phase 2 output).
    remap: Vec<AtomicU32>,
}

impl Shard {
    fn new(mut table: SymbolTable) -> Self {
        let names = &table.names;
        let n = names.len();
        let mut keys: Vec<(u128, u32)> = (0..n as u32)
            .map(|i| (prefix(names.resolve(NameId(i))), i))
            .collect();
        keys.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| names.resolve(NameId(a.1)).cmp(names.resolve(NameId(b.1))))
        });
        table.rank.clear();
        table.rank.resize(n, 0);
        for (r, &(_, id)) in keys.iter().enumerate() {
            table.rank[id as usize] = r as u32 + 1;
        }
        let rank = &table.rank;
        let rk = |id: NameId| if id.is_some() { rank[id.0 as usize] } else { 0 };
        // Stable, so equal keys keep insertion (source) order: deterministic output.
        table
            .rows
            .sort_by_key(|r| (rk(r.module), rk(r.name), r.arity_max, r.file, r.line));
        let remap = (0..n).map(|_| AtomicU32::new(0)).collect();
        Shard { table, keys, remap }
    }

    /// Sort key of a row's module: `NONE` before every name.
    #[inline]
    fn module_key(&self, r: &Candidate) -> (u8, u128) {
        if r.module.is_some() {
            let rank = self.table.rank[r.module.0 as usize];
            (1, self.keys[rank as usize - 1].0)
        } else {
            (0, 0)
        }
    }
}

/// A barrier that spins briefly before yielding. The phases between barriers last
/// ~0.1 ms, so a parked-thread barrier (`std::sync::Barrier`: mutex + condvar) loses more
/// to waking 16 threads one after another (~0.3 ms measured) than the phase takes.
struct SpinBarrier {
    n: usize,
    arrived: AtomicUsize,
    generation: AtomicUsize,
}

impl SpinBarrier {
    fn new(n: usize) -> Self {
        Self {
            n,
            arrived: AtomicUsize::new(0),
            generation: AtomicUsize::new(0),
        }
    }

    fn wait(&self) {
        let g = self.generation.load(Ordering::Acquire);
        if self.arrived.fetch_add(1, Ordering::AcqRel) + 1 == self.n {
            // Reset before releasing: the next phase's arrivals happen after they observe
            // the new generation.
            self.arrived.store(0, Ordering::Relaxed);
            self.generation.store(g + 1, Ordering::Release);
            return;
        }
        let mut spins = 0u32;
        while self.generation.load(Ordering::Acquire) == g {
            if spins < 2048 {
                spins += 1;
                std::hint::spin_loop();
            } else {
                // Oversubscribed (more workers than free cores): let the others run.
                std::thread::yield_now();
            }
        }
    }
}

/// Shared state of one parallel merge.
pub(crate) struct ColdMerge {
    workers: usize,
    barrier: SpinBarrier,
    shards: Vec<OnceLock<Shard>>,
    /// Per partition: `(shard, local id, hash)` of each unique name, in string order.
    names: Vec<OnceLock<Vec<(u32, u32, u64)>>>,
    /// Per partition: rows in final order.
    rows: Vec<OnceLock<Vec<Candidate>>>,
}

impl ColdMerge {
    /// A merge for `workers` threads; each must call [`Self::run`] exactly once with a
    /// distinct index.
    pub(crate) fn new(workers: usize) -> Self {
        let workers = workers.max(1);
        Self {
            workers,
            barrier: SpinBarrier::new(workers),
            shards: (0..workers).map(|_| OnceLock::new()).collect(),
            names: (0..workers).map(|_| OnceLock::new()).collect(),
            rows: (0..workers).map(|_| OnceLock::new()).collect(),
        }
    }

    /// Worker `w`'s part of the merge; blocks until every worker has contributed.
    pub(crate) fn run(&self, w: usize, table: SymbolTable) {
        let _ = self.shards[w].set(Shard::new(table));
        self.barrier.wait();
        let shards: Vec<&Shard> = self
            .shards
            .iter()
            .map(|s| {
                s.get()
                    .expect("every worker set its shard before the barrier")
            })
            .collect();
        let bounds = bounds(&shards, self.workers);
        let (lo, hi) = (bounds[w], bounds[w + 1]);
        let last = w + 1 == self.workers;
        let _ = self.names[w].set(merge_names(&shards, w as u32, lo, hi, last));
        self.barrier.wait();

        let mut offsets = Vec::with_capacity(self.workers);
        let mut total = 0u32;
        for p in &self.names {
            offsets.push(total);
            total += p.get().map_or(0, |v| v.len() as u32);
        }
        let lo_key = if w == 0 { (0, 0) } else { (1, lo) };
        let hi_key = if w + 1 == self.workers {
            (2, 0)
        } else {
            (1, hi)
        };
        let mut rows = Vec::new();
        for sh in &shards {
            let rs = &sh.table.rows;
            let a = rs.partition_point(|r| sh.module_key(r) < lo_key);
            let b = a + rs[a..].partition_point(|r| sh.module_key(r) < hi_key);
            let map = |id: NameId| {
                if id.is_some() {
                    let v = sh.remap[id.0 as usize].load(Ordering::Relaxed);
                    NameId(offsets[(v >> SHIFT) as usize] + (v & INDEX_MASK))
                } else {
                    NameId::NONE
                }
            };
            rows.extend(rs[a..b].iter().map(|r| Candidate {
                module: map(r.module),
                name: map(r.name),
                ..*r
            }));
        }
        // Global IDs are string ranks; every shard's run is already in this order, so the
        // stable sort only merges runs.
        let rk = |id: NameId| if id.is_some() { id.0 + 1 } else { 0 };
        rows.sort_by_key(|r| (rk(r.module), rk(r.name), r.arity_max, r.file, r.line));
        let _ = self.rows[w].set(rows);
    }

    /// Assembles the finished table once every worker's [`Self::run`] has returned.
    pub(crate) fn finish(self, files: Vec<FileInfo>) -> SymbolTable {
        let shards: Vec<Shard> = self
            .shards
            .into_iter()
            .filter_map(|s| s.into_inner())
            .collect();
        let parts: Vec<Vec<(u32, u32, u64)>> = self
            .names
            .into_iter()
            .map(|p| p.into_inner().unwrap_or_default())
            .collect();
        let count: usize = parts.iter().map(Vec::len).sum();
        let bytes: usize = shards.iter().map(|s| s.table.names.arena_bytes()).sum();
        let mut names = Interner::with_capacity(count, bytes);
        for part in &parts {
            for &(s, id, h) in part {
                names.push_hashed(shards[s as usize].table.names.resolve(NameId(id)), h);
            }
        }
        let mut rows = Vec::with_capacity(shards.iter().map(|s| s.table.rows.len()).sum());
        for p in self.rows {
            rows.extend(p.into_inner().unwrap_or_default());
        }
        let n = names.len() as u32;
        SymbolTable {
            names,
            files,
            rows,
            rank: (1..=n).collect(),
            sorted: true,
            scratch_mods: Vec::new(),
            scratch_name: String::new(),
        }
    }
}

/// `workers + 1` nondecreasing prefix bounds; partition `p` is `[b[p], b[p+1])`, the last
/// one inclusive of everything above.
fn bounds(shards: &[&Shard], workers: usize) -> Vec<u128> {
    let mut sample: Vec<u128> = shards
        .iter()
        .flat_map(|s| s.keys.iter().step_by(SAMPLE).map(|k| k.0))
        .collect();
    sample.sort_unstable();
    let mut b = Vec::with_capacity(workers + 1);
    b.push(0);
    for p in 1..workers {
        b.push(
            sample
                .get(p * sample.len() / workers)
                .copied()
                .unwrap_or(u128::MAX),
        );
    }
    // The last partition is unbounded above (see `merge_names`).
    b.push(u128::MAX);
    b
}

/// K-way merge of the names with prefix in `[lo, hi)` (the last partition: `[lo, ∞)`).
fn merge_names(
    shards: &[&Shard],
    part: u32,
    lo: u128,
    hi: u128,
    last_part: bool,
) -> Vec<(u32, u32, u64)> {
    let mut ends = Vec::with_capacity(shards.len());
    let mut pos = Vec::with_capacity(shards.len());
    let mut heap: BinaryHeap<Reverse<(u128, &str, u32)>> = BinaryHeap::with_capacity(shards.len());
    for (si, sh) in shards.iter().enumerate() {
        let a = sh.keys.partition_point(|k| k.0 < lo);
        let b = if last_part {
            sh.keys.len()
        } else {
            a + sh.keys[a..].partition_point(|k| k.0 < hi)
        };
        pos.push(a);
        ends.push(b);
        if a < b {
            let (k, id) = sh.keys[a];
            heap.push(Reverse((k, sh.table.names.resolve(NameId(id)), si as u32)));
        }
    }
    let mut out: Vec<(u32, u32, u64)> = Vec::new();
    let mut last: Option<(u128, &str)> = None;
    while let Some(Reverse((k, s, si))) = heap.pop() {
        let sh = shards[si as usize];
        let i = pos[si as usize];
        let id = sh.keys[i].1;
        if last != Some((k, s)) {
            out.push((si, id, hash(s.as_bytes())));
            last = Some((k, s));
        }
        let slot = (part << SHIFT) | (out.len() as u32 - 1);
        sh.remap[id as usize].store(slot, Ordering::Relaxed);
        pos[si as usize] = i + 1;
        if i + 1 < ends[si as usize] {
            let (k, id) = sh.keys[i + 1];
            heap.push(Reverse((k, sh.table.names.resolve(NameId(id)), si)));
        }
    }
    debug_assert!(out.len() <= INDEX_MASK as usize);
    out
}
