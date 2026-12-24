//! VSC-21 / ZED-29: `cat` of a binary file. Random bytes are parsed in [`FEED_SLICE`]
//! pieces, as the session's reader does under its lock; no piece may hold the lock long
//! enough to stall a frame, the whole flood parses at a steady rate, and memory stays
//! bounded by the scrollback.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

use std::time::{Duration, Instant};

use ide_term::emu::{Emu, Frame, Size};
use ide_term::session::FEED_SLICE;

/// Debug builds are about this much slower than release.
const SLOW: u32 = if cfg!(debug_assertions) { 15 } else { 1 };

fn random(n: usize, mut seed: u64) -> Vec<u8> {
    let mut v = Vec::with_capacity(n);
    while v.len() < n {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        v.extend_from_slice(&seed.to_le_bytes());
    }
    v.truncate(n);
    v
}

#[cfg(target_os = "linux")]
fn rss_kib() -> u64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap();
    let pages: u64 = s.split(' ').nth(1).unwrap().parse().unwrap();
    pages * 4
}

#[test]
fn a_binary_flood_parses_in_short_slices_with_bounded_memory() {
    let mb = if cfg!(debug_assertions) { 4 } else { 32 };
    let bytes = random(mb << 20, 0x9E37_79B9_7F4A_7C15);
    let mut e = Emu::new(Size::new(40, 120), 10_000);
    // Warm up: fill the scrollback so later growth would be a leak.
    for s in bytes[..1 << 20].chunks(FEED_SLICE) {
        e.feed(s);
    }
    #[cfg(target_os = "linux")]
    let rss0 = rss_kib();
    let start = Instant::now();
    let mut worst = Duration::ZERO;
    for s in bytes.chunks(FEED_SLICE) {
        let t = Instant::now();
        e.feed(s);
        worst = worst.max(t.elapsed());
    }
    let total = start.elapsed();
    let mut f = Frame::default();
    e.snapshot(&mut f);
    let rate = (mb as f64) / total.as_secs_f64();
    eprintln!(
        "flood: {mb} MiB in {total:?} ({rate:.1} MiB/s), worst slice {worst:?}, history {}",
        f.history
    );
    // A frame is 16 ms; one slice must leave most of it to the UI thread.
    assert!(
        worst < Duration::from_millis(8) * SLOW,
        "a {FEED_SLICE}-byte slice held the screen for {worst:?}"
    );
    assert!(f.history <= 10_000);
    #[cfg(target_os = "linux")]
    {
        let grown = rss_kib().saturating_sub(rss0);
        assert!(
            grown < 64 << 10,
            "memory grew by {grown} KiB during the flood"
        );
    }
    // Still a working terminal afterwards: a reset and text show up.
    e.feed(b"\x1bc\x1b[0mok");
    e.snapshot(&mut f);
    assert!(f.rows[0].text.starts_with("ok"), "{:?}", f.rows[0].text);
}
