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
//!    workers compute identically). Worker `p` merges the shards' names in range `p`,
//!    deduplicates, and records each shard name's slot as `(p, index)` in that shard's
//!    atomic remap array.
//! 3. Worker `p` writes its names' text and hash-table slots (global ID = names before
//!    range `p` + index), and takes the rows whose *module* falls in its row range (cut from
//!    a sample of row module keys, so rows spread evenly), remaps their names and merges
//!    them.
//!
//! The calling thread then only concatenates: name text (already in string order, so a
//! name's ID is its rank), the hash table (already filled) and rows (already in final
//! order). Output is independent of how files were distributed over workers.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use super::{Candidate, FileInfo, SymbolTable};
use crate::intern::{Interner, NameId, hash};

/// Name slots per partition are packed as `partition << SHIFT | index`.
const SHIFT: u32 = 24;
const INDEX_MASK: u32 = (1 << SHIFT) - 1;
/// Key sample stride for the partition bounds.
const SAMPLE: usize = 32;

/// First 16 bytes, big-endian, zero-padded: orders like the string (ties need the string).
#[inline]
fn prefix(s: &str) -> u128 {
    let mut k = [0u8; 16];
    let b = s.as_bytes();
    let n = b.len().min(16);
    k[..n].copy_from_slice(&b[..n]);
    u128::from_be_bytes(k)
}

/// A barrier for the merge phases: spins briefly, then parks.
///
/// The phases last ~0.1 ms, and a mutex + condvar barrier (`std::sync::Barrier`) wakes 16
/// threads one after another through the mutex (~0.3 ms measured). Spinning alone is no
/// better: workers that finish scanning early wait ~0.2 ms for the last one, and spinning
/// or `yield_now` loops (~3k syscalls per index) take execution resources from the
/// hyperthread siblings still scanning. So: a short spin for the common near-simultaneous
/// arrival, then `park` until the last arrival unparks every parked waiter.
struct Barrier {
    n: usize,
    arrived: AtomicUsize,
    generation: AtomicUsize,
    /// Per worker: its thread (set on its first park) and whether it may be parked.
    threads: Vec<OnceLock<std::thread::Thread>>,
    parked: Vec<AtomicBool>,
}

impl Barrier {
    fn new(n: usize) -> Self {
        Self {
            n,
            arrived: AtomicUsize::new(0),
            generation: AtomicUsize::new(0),
            threads: (0..n).map(|_| OnceLock::new()).collect(),
            parked: (0..n).map(|_| AtomicBool::new(false)).collect(),
        }
    }

    /// Worker `w` waits for all `n`.
    fn wait(&self, w: usize) {
        let g = self.generation.load(Ordering::Acquire);
        if self.arrived.fetch_add(1, Ordering::AcqRel) + 1 == self.n {
            // Reset before releasing: the next phase's arrivals happen after they observe
            // the new generation.
            self.arrived.store(0, Ordering::Relaxed);
            self.generation.store(g + 1, Ordering::SeqCst);
            for (i, p) in self.parked.iter().enumerate() {
                if p.load(Ordering::SeqCst)
                    && let Some(t) = self.threads[i].get()
                {
                    t.unpark();
                }
            }
            return;
        }
        for _ in 0..1024 {
            if self.generation.load(Ordering::Acquire) != g {
                return;
            }
            std::hint::spin_loop();
        }
        let _ = self.threads[w].set(std::thread::current());
        // Announce, then re-check (SeqCst on both sides): either the releaser sees the
        // flag and unparks, or this load sees the new generation.
        self.parked[w].store(true, Ordering::SeqCst);
        while self.generation.load(Ordering::SeqCst) == g {
            std::thread::park();
        }
        self.parked[w].store(false, Ordering::Relaxed);
    }
}

/// A worker's shard, sorted.
struct Shard {
    table: SymbolTable,
    /// `(prefix, local id)` in string order.
    keys: Vec<(u128, u32)>,
    /// Local id → packed `(partition, index)` (phase 2 output).
    remap: Vec<AtomicU32>,
}

/// Row order: (module, member, arity, file, line), names by rank (`NONE` first).
#[inline]
fn row_key(r: &Candidate, rk: impl Fn(NameId) -> u64) -> (u64, u64, u32) {
    (
        (rk(r.module) << 32) | rk(r.name),
        (u64::from(r.arity_max) << 32) | u64::from(r.file.0),
        r.line,
    )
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
        let rk = |id: NameId| -> u64 {
            if id.is_some() {
                u64::from(rank[id.0 as usize])
            } else {
                0
            }
        };
        // Stable, so equal keys keep insertion (source) order: deterministic output.
        table.rows.sort_by_key(|r| row_key(r, rk));
        let remap = (0..n).map(|_| AtomicU32::new(0)).collect();
        Shard { table, keys, remap }
    }

    /// Partition key of a row's module: 0 for `NONE`, else the module's prefix (at least
    /// 1, so `NONE` sorts first). Nondecreasing along the sorted rows.
    #[inline]
    fn module_key(&self, r: &Candidate) -> u128 {
        if r.module.is_some() {
            let rank = self.table.rank[r.module.0 as usize];
            self.keys[rank as usize - 1].0.max(1)
        } else {
            0
        }
    }
}

/// Phase 3 output of one worker.
#[derive(Default)]
struct Chunk {
    /// Its names' text, concatenated in order.
    arena: String,
    /// End of each name within `arena`.
    ends: Vec<u32>,
    /// Its rows, in final order.
    rows: Vec<Candidate>,
}

/// Shared state of one parallel merge.
pub(crate) struct ColdMerge {
    workers: usize,
    barrier: Barrier,
    shards: Vec<OnceLock<Shard>>,
    /// Per partition: `(shard, local id)` of each unique name, in string order.
    names: Vec<OnceLock<Vec<(u32, u32)>>>,
    /// The merged interner's open-addressing table (see [`Interner`]), filled in phase 3.
    slots: OnceLock<Vec<AtomicU32>>,
    chunks: Vec<OnceLock<Chunk>>,
}

impl ColdMerge {
    /// A merge for `workers` threads; each must call [`Self::run`] exactly once with a
    /// distinct index.
    pub(crate) fn new(workers: usize) -> Self {
        let workers = workers.max(1);
        Self {
            workers,
            barrier: Barrier::new(workers),
            shards: (0..workers).map(|_| OnceLock::new()).collect(),
            names: (0..workers).map(|_| OnceLock::new()).collect(),
            slots: OnceLock::new(),
            chunks: (0..workers).map(|_| OnceLock::new()).collect(),
        }
    }

    /// Worker `w`'s part of the merge; blocks until every worker has contributed.
    pub(crate) fn run(&self, w: usize, table: SymbolTable) {
        let _ = self.shards[w].set(Shard::new(table));
        self.barrier.wait(w);

        // Phase 2: names.
        let shards: Vec<&Shard> = self
            .shards
            .iter()
            .map(|s| {
                s.get()
                    .expect("every worker set its shard before the barrier")
            })
            .collect();
        let last = w + 1 == self.workers;
        let name_bounds = bounds(
            shards
                .iter()
                .flat_map(|s| s.keys.iter().step_by(SAMPLE).map(|k| k.0)),
            self.workers,
        );
        let _ = self.names[w].set(merge_names(
            &shards,
            w as u32,
            name_bounds[w],
            name_bounds[w + 1],
            last,
        ));
        // Sized from an upper bound (names before deduplication) so it can be allocated
        // before the count is known; load stays ≤ 1/2 as the interner requires.
        let slots = self.slots.get_or_init(|| {
            let upper: usize = shards.iter().map(|s| s.keys.len()).sum();
            let len = (upper * 2).next_power_of_two().max(64);
            (0..len).map(|_| AtomicU32::new(0)).collect()
        });
        self.barrier.wait(w);

        // Phase 3: name text and table slots of partition `w`, rows of row range `w`.
        let mut offsets = Vec::with_capacity(self.workers);
        let mut total = 0u32;
        for p in &self.names {
            offsets.push(total);
            total += p.get().map_or(0, |v| v.len() as u32);
        }
        let mine = self.names[w].get().map_or(&[][..], Vec::as_slice);
        let mut chunk = Chunk {
            arena: String::with_capacity(mine.len() * 16),
            ends: Vec::with_capacity(mine.len()),
            rows: Vec::new(),
        };
        let mask = slots.len() - 1;
        for (k, &(si, id)) in mine.iter().enumerate() {
            let s = shards[si as usize].table.names.resolve(NameId(id));
            chunk.arena.push_str(s);
            chunk.ends.push(chunk.arena.len() as u32);
            let gid = offsets[w] + k as u32;
            let mut i = hash(s.as_bytes()) as usize & mask;
            while slots[i]
                .compare_exchange(0, gid + 1, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
            {
                i = (i + 1) & mask;
            }
        }

        // Rows by module key, cut at quantiles of the rows' own module keys (names are a
        // poor proxy: a few modules own most rows).
        let row_bounds = bounds(
            shards.iter().flat_map(|sh| {
                sh.table
                    .rows
                    .iter()
                    .step_by(SAMPLE)
                    .map(|r| sh.module_key(r))
            }),
            self.workers,
        );
        let (lo, hi) = (row_bounds[w], row_bounds[w + 1]);
        for sh in &shards {
            let rs = &sh.table.rows;
            let a = if w == 0 {
                0
            } else {
                rs.partition_point(|r| sh.module_key(r) < lo)
            };
            let b = if last {
                rs.len()
            } else {
                a + rs[a..].partition_point(|r| sh.module_key(r) < hi)
            };
            let map = |id: NameId| {
                if id.is_some() {
                    let v = sh.remap[id.0 as usize].load(Ordering::Relaxed);
                    NameId(offsets[(v >> SHIFT) as usize] + (v & INDEX_MASK))
                } else {
                    NameId::NONE
                }
            };
            chunk.rows.extend(rs[a..b].iter().map(|r| Candidate {
                module: map(r.module),
                name: map(r.name),
                ..*r
            }));
        }
        // Global IDs are string ranks; every shard's run is already in this order, so the
        // stable sort only merges runs.
        let rk = |id: NameId| -> u64 { if id.is_some() { u64::from(id.0) + 1 } else { 0 } };
        chunk.rows.sort_by_key(|r| row_key(r, rk));
        let _ = self.chunks[w].set(chunk);
    }

    /// Assembles the finished table once every worker's [`Self::run`] has returned.
    pub(crate) fn finish(self, files: Vec<FileInfo>) -> SymbolTable {
        let chunks: Vec<Chunk> = self
            .chunks
            .into_iter()
            .map(|c| c.into_inner().unwrap_or_default())
            .collect();
        let bytes: usize = chunks.iter().map(|c| c.arena.len()).sum();
        let count: usize = chunks.iter().map(|c| c.ends.len()).sum();
        let rows_len: usize = chunks.iter().map(|c| c.rows.len()).sum();
        let mut arena = String::with_capacity(bytes);
        let mut ends = Vec::with_capacity(count);
        let mut rows = Vec::with_capacity(rows_len);
        for c in &chunks {
            let base = arena.len() as u32;
            arena.push_str(&c.arena);
            ends.extend(c.ends.iter().map(|e| base + e));
            rows.extend_from_slice(&c.rows);
        }
        let names = match self.slots.into_inner() {
            Some(s) => Interner::from_parts(
                arena,
                ends,
                s.into_iter().map(AtomicU32::into_inner).collect(),
            ),
            None => Interner::new(),
        };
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

/// `workers + 1` nondecreasing bounds from a key sample; partition `p` is
/// `[b[p], b[p+1])`, the last one inclusive of everything above.
fn bounds(sample: impl Iterator<Item = u128>, workers: usize) -> Vec<u128> {
    let mut sample: Vec<u128> = sample.collect();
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
    // The last partition is unbounded above (callers special-case it).
    b.push(u128::MAX);
    b
}

/// Merge of the names with prefix in `[lo, hi)` (the last partition: `[lo, ∞)`):
/// gathered from every shard, sorted, deduplicated.
fn merge_names(
    shards: &[&Shard],
    part: u32,
    lo: u128,
    hi: u128,
    last_part: bool,
) -> Vec<(u32, u32)> {
    let mut all: Vec<(u128, &str, u32, u32)> = Vec::new();
    for (si, sh) in shards.iter().enumerate() {
        let a = sh.keys.partition_point(|k| k.0 < lo);
        let b = if last_part {
            sh.keys.len()
        } else {
            a + sh.keys[a..].partition_point(|k| k.0 < hi)
        };
        all.extend(
            sh.keys[a..b]
                .iter()
                .map(|&(k, id)| (k, sh.table.names.resolve(NameId(id)), si as u32, id)),
        );
    }
    // Copies of one name (from several shards) are equal in (key, text); which becomes the
    // representative does not matter, the text is the same.
    all.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(all.len());
    let mut prev: Option<(u128, &str)> = None;
    for &(k, s, si, id) in &all {
        if prev != Some((k, s)) {
            out.push((si, id));
            prev = Some((k, s));
        }
        let slot = (part << SHIFT) | (out.len() as u32 - 1);
        shards[si as usize].remap[id as usize].store(slot, Ordering::Relaxed);
    }
    debug_assert!(out.len() <= INDEX_MASK as usize);
    out
}
