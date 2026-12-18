//! Counting-allocator tests, including the ticket A-02 acceptance check that a deliberately
//! allocating sample fails the allocation assertion.

use ide_perf::alloc::{CountingAlloc, measure};
use ide_perf::assert_allocs;

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc::system();

/// Sample "hot" operation: sums bytes into a caller-provided, reused buffer.
fn steady_state_sample(scratch: &mut Vec<u64>, input: &[u8]) -> u64 {
    scratch.clear();
    scratch.extend(input.iter().map(|&b| u64::from(b)));
    scratch.iter().sum()
}

/// The same operation, deliberately allocating a fresh buffer on every call.
fn allocating_sample(input: &[u8]) -> u64 {
    let scratch: Vec<u64> = input.iter().map(|&b| u64::from(b)).collect();
    scratch.iter().sum()
}

#[test]
fn steady_state_sample_allocates_nothing() {
    let input = [7u8; 256];
    let mut scratch = Vec::new();
    // Warm-up grows the buffer once; the steady state must not allocate.
    assert_eq!(steady_state_sample(&mut scratch, &input), 7 * 256);
    let sum = assert_allocs!(0, || steady_state_sample(&mut scratch, &input));
    assert_eq!(sum, 7 * 256);
}

#[test]
#[should_panic(expected = "expected 0 allocation(s), measured 1")]
fn allocating_sample_fails_the_assertion() {
    let input = [7u8; 256];
    assert_allocs!(0, || allocating_sample(&input));
}

#[test]
fn upper_bound_form() {
    let v = assert_allocs!(<= 2, || vec![1u8; 32]);
    assert_eq!(v.len(), 32);
}

#[test]
#[should_panic(expected = "at most 0 allocation(s)")]
fn upper_bound_form_fails() {
    assert_allocs!(<= 0, || vec![1u8; 32]);
}

#[test]
#[should_panic(expected = "lower the expectation")]
fn exact_count_also_fails_on_improvement() {
    assert_allocs!(1, || 42);
}

#[test]
fn counts_are_per_thread() {
    // Other test threads allocate concurrently; a long measured window must still see only
    // this thread's allocations.
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                for _ in 0..10_000 {
                    std::hint::black_box(vec![0u8; 64]);
                }
            });
        }
        let ((), stats) = measure(|| {
            for _ in 0..1000 {
                std::hint::black_box(0u64);
            }
        });
        assert_eq!(stats.total(), 0);
    });
}

#[test]
fn reports_bytes_reallocs_and_deallocs() {
    let ((), stats) = measure(|| {
        let mut v: Vec<u8> = Vec::with_capacity(8);
        v.extend_from_slice(&[0; 9]); // forces one realloc
        drop(std::hint::black_box(v));
    });
    assert_eq!(stats.allocs, 1);
    assert_eq!(stats.reallocs, 1);
    assert_eq!(stats.deallocs, 1);
    assert!(stats.bytes >= 8 + 9);
}

#[test]
fn nested_measurements_add_up() {
    let ((), outer) = measure(|| {
        std::hint::black_box(Box::new(1u32));
        let ((), inner) = measure(|| {
            std::hint::black_box(Box::new(2u32));
        });
        assert_eq!(inner.allocs, 1);
    });
    assert_eq!(outer.allocs, 2);
}
