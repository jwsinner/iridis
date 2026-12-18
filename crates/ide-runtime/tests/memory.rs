//! A slow consumer must not cause unbounded memory growth (A-11a acceptance).
//!
//! This binary installs an allocator that tracks live heap bytes across **all** threads (the
//! counting allocator in ide-perf is per-thread by design, but here the growth would happen
//! on the channel's reader thread). The child floods 64 MiB of events at a consumer that does
//! not read; the process's peak live heap must stay within the configured queue bound plus a
//! fixed slack, under both overflow policies. Only one test, so nothing else allocates in
//! parallel.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::thread;
use std::time::Duration;

use ide_runtime::channel::client::{ClientOptions, TestClient};
use ide_runtime::channel::{ChannelConfig, Incoming, Kind, Listener, Overflow, Side};

struct LiveBytes;

static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

fn add(n: isize) {
    let now = LIVE.fetch_add(n, Ordering::Relaxed) + n;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: forwards every call to `System` unchanged; the bookkeeping only touches atomics.
unsafe impl GlobalAlloc for LiveBytes {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size() as isize);
        // SAFETY: forwarded unchanged.
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        add(l.size() as isize);
        // SAFETY: forwarded unchanged.
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        // SAFETY: forwarded unchanged.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        add(new as isize - l.size() as isize);
        // SAFETY: forwarded unchanged.
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: LiveBytes = LiveBytes;

const QUEUE_BYTES: usize = 1024 * 1024;
const EVENT: usize = 1024;
const EVENTS: u64 = 64 * 1024; // 64 MiB in total
/// Fixed costs on top of the queue bound: thread stacks are not heap, but thread spawn
/// bookkeeping, the test client's batch buffer, socket clones, channel blocks and the
/// buffer pool (64 recycled 1 KiB buffers) are.
const SLACK: isize = 512 * 1024;

fn scenario(overflow: Overflow) {
    let cfg = ChannelConfig {
        overflow,
        queue_bytes: QUEUE_BYTES,
        queue_items: 1_000_000, // let the byte bound be the binding one
        ..ChannelConfig::default()
    };
    let listener = Listener::bind(cfg).unwrap();
    let [(_, port), (_, token)] = listener.env_vars();
    let port: u16 = port.parse().unwrap();
    let mut client = TestClient::connect(port, &token, &ClientOptions::default()).unwrap();
    let conn = listener.accept(Duration::from_secs(5)).unwrap();

    let baseline = LIVE.load(Ordering::Relaxed);
    PEAK.store(baseline, Ordering::Relaxed);

    let flood = thread::spawn(move || {
        let payload = [0x42u8; EVENT];
        for _ in 0..EVENTS {
            client.event(1, &payload).unwrap();
        }
        // Sync point: once the host has processed this request, every event before it has
        // been queued or dropped.
        client.request(1, 9, b"").unwrap();
        client
    });

    match overflow {
        Overflow::Block => {
            // The child stalls on TCP backpressure; give it time to fill everything it can.
            thread::sleep(Duration::from_millis(1500));
            assert!(
                !flood.is_finished(),
                "64 MiB cannot be absorbed by a stalled consumer"
            );
            let grown = PEAK.load(Ordering::Relaxed) - baseline;
            eprintln!("block: peak heap growth {grown} bytes, {:?}", conn.stats());
            assert!(
                grown <= QUEUE_BYTES as isize + SLACK,
                "peak heap grew by {grown} bytes while stalled (bound {QUEUE_BYTES} + {SLACK})"
            );
            assert!(conn.stats().blocked > 0);
            // Drain everything: lossless.
            let mut n = 0u64;
            loop {
                match conn.recv_timeout(Duration::from_secs(10)).unwrap() {
                    Incoming::Event(m) => {
                        n += 1;
                        conn.recycle(m);
                    }
                    Incoming::Request(m) => {
                        assert_eq!(m.method, 9);
                        break;
                    }
                    o => panic!("{o:?}"),
                }
            }
            assert_eq!(n, EVENTS);
            flood.join().unwrap();
        }
        Overflow::DropNewest => {
            // The child never blocks for long: the host reads and discards. The BUSY answer
            // to the final request arrives once everything was processed.
            let mut client = flood.join().unwrap();
            let h = client.recv().unwrap().unwrap();
            assert_eq!((h.kind, h.id), (Kind::Error, 1));
            let grown = PEAK.load(Ordering::Relaxed) - baseline;
            eprintln!("drop: peak heap growth {grown} bytes, {:?}", conn.stats());
            assert!(
                grown <= QUEUE_BYTES as isize + SLACK,
                "peak heap grew by {grown} bytes (bound {QUEUE_BYTES} + {SLACK})"
            );
            let mut kept = 0u64;
            while let Some(item) = conn.try_recv().unwrap() {
                match item {
                    Incoming::Event(m) => {
                        kept += 1;
                        conn.recycle(m);
                    }
                    o => panic!("{o:?}"),
                }
            }
            let dropped = conn.stats().dropped_by_host;
            assert_eq!(kept + dropped, EVENTS);
            assert!(
                dropped > EVENTS / 2,
                "most of 64 MiB must be dropped, got {dropped}"
            );
            client.event(1, b"after").unwrap();
            assert_eq!(
                conn.recv().unwrap(),
                Incoming::Dropped {
                    origin: Side::Host,
                    method: 0,
                    count: dropped
                }
            );
        }
    }
    let s = conn.stats();
    assert!(s.peak_queued_bytes <= QUEUE_BYTES + EVENT + 64, "{s:?}");
}

#[test]
fn slow_consumer_memory_is_bounded() {
    scenario(Overflow::Block);
    scenario(Overflow::DropNewest);
}
