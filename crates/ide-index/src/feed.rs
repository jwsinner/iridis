//! The cold index's work feed (ADR 0072): the walking thread publishes batches of files
//! while it walks; workers claim batches as they appear. Overlaps the directory walk
//! (serial, syscall-bound) with extraction instead of running it first.
//!
//! An append-only log of write-once slots, without locks: slot `k` lives in segment
//! `s = log2(k / BASE + 1)` of `BASE << s` slots, so the log grows without moving published
//! batches. Only one thread publishes; any number claim.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Slots in segment 0.
const BASE: usize = 64;
/// Segments: `BASE * (2^SEGS - 1)` slots, far more batches than any workspace has files.
const SEGS: usize = 24;

/// Files of one batch: `(file id, path, under deps/)`.
pub(crate) type Batch = Vec<(u32, PathBuf, bool)>;

/// A log of write-once work items `T` (file batches, or [`crate::workspace::Work`]).
pub(crate) struct Feed<T = Batch> {
    segs: Vec<OnceLock<Box<[OnceLock<T>]>>>,
    /// Slots published (written by the publisher only).
    published: AtomicUsize,
    /// Slots claimed by workers.
    claimed: AtomicUsize,
    /// No more batches will be published.
    done: AtomicBool,
}

impl<T> Feed<T> {
    pub(crate) fn new() -> Self {
        Self {
            segs: (0..SEGS).map(|_| OnceLock::new()).collect(),
            published: AtomicUsize::new(0),
            claimed: AtomicUsize::new(0),
            done: AtomicBool::new(false),
        }
    }

    fn slot(&self, k: usize) -> Option<&OnceLock<T>> {
        let s = (k / BASE + 1).ilog2() as usize;
        let seg = self.segs.get(s)?.get_or_init(|| {
            (0..BASE << s)
                .map(|_| OnceLock::new())
                .collect::<Vec<_>>()
                .into_boxed_slice()
        });
        seg.get(k - BASE * ((1 << s) - 1))
    }

    /// Publishes the next batch (single publisher). Returns batches published so far.
    pub(crate) fn publish(&self, batch: T) -> usize {
        let k = self.published.load(Ordering::Relaxed);
        let slot = self.slot(k).expect("feed capacity exceeds any workspace");
        let _ = slot.set(batch);
        self.published.store(k + 1, Ordering::Release);
        k + 1
    }

    /// No more batches: waiting workers drain what is left and stop.
    pub(crate) fn close(&self) {
        self.done.store(true, Ordering::Release);
    }

    /// Claims the next batch, waiting for the publisher if it is behind; `None` once the
    /// feed is closed and drained.
    pub(crate) fn claim(&self) -> Option<&T> {
        let k = self.claimed.fetch_add(1, Ordering::Relaxed);
        let slot = self.slot(k)?;
        let mut spins = 0u32;
        loop {
            if let Some(b) = slot.get() {
                return Some(b);
            }
            if self.done.load(Ordering::Acquire) {
                // Everything was published before `done`; re-check the slot.
                return slot.get();
            }
            // The walker publishes a batch every few microseconds: spin briefly, then give
            // the core away (it may be the walker's hyperthread sibling).
            spins += 1;
            if spins < 64 {
                std::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }
    }

    /// Every published batch, in publication order (after all workers have finished).
    pub(crate) fn into_batches(self) -> impl Iterator<Item = T> {
        let n = self.published.into_inner();
        self.segs
            .into_iter()
            .filter_map(OnceLock::into_inner)
            .flat_map(|seg| seg.into_vec().into_iter())
            .take(n)
            .filter_map(OnceLock::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_cross_segments() {
        let feed: Feed = Feed::new();
        let n = BASE * 7 + 3;
        for i in 0..n {
            feed.publish(vec![(i as u32, PathBuf::new(), false)]);
        }
        feed.close();
        let mut seen = 0;
        while let Some(b) = feed.claim() {
            assert_eq!(b[0].0, seen);
            seen += 1;
        }
        assert_eq!(seen as usize, n);
        let ids: Vec<u32> = feed.into_batches().map(|b| b[0].0).collect();
        assert_eq!(ids, (0..n as u32).collect::<Vec<_>>());
    }

    #[test]
    fn concurrent_claims_see_every_batch_once() {
        let feed: Feed = Feed::new();
        let n = 5000u32;
        let total: u64 = std::thread::scope(|s| {
            let hs: Vec<_> = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        let mut sum = 0u64;
                        while let Some(b) = feed.claim() {
                            sum += u64::from(b[0].0);
                        }
                        sum
                    })
                })
                .collect();
            for i in 0..n {
                feed.publish(vec![(i, PathBuf::new(), false)]);
            }
            feed.close();
            hs.into_iter().map(|h| h.join().unwrap()).sum()
        });
        assert_eq!(total, u64::from(n) * u64::from(n - 1) / 2);
    }
}
