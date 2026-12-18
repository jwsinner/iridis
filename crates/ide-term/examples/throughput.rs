//! Parse throughput and snapshot cost of the terminal core (ADR 0410,
//! `docs/perf/c-06-terminal.md`), against the previous core (vt100 0.18, ADR 0341).
//!
//! ```text
//! cargo run --release -p ide-term --example throughput -- [MB] [rows] [cols]
//! ```
//!
//! Workloads (each `MB` megabytes, default 50): plain log lines, SGR-coloured log lines
//! (Logger/`ls --color` style), mixed UTF-8 with wide characters, and a full-screen
//! program (the htop capture replayed). For each: MB/s for alacritty_terminal through
//! [`Emu::feed`] and for vt100, then the snapshot cost: a full-screen rebuild after a
//! scroll, a one-row change, and an unchanged screen.

use std::hint::black_box;
use std::time::{Duration, Instant};

use ide_term::emu::{Emu, Frame, Size};

fn workload(kind: &str, bytes: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes + 4096);
    let mut i: u64 = 0;
    match kind {
        "htop" => {
            let cap = std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/captures/htop.bin"),
            )
            .unwrap();
            // The redraw part (after entering the alternate screen), repeated.
            let start = cap.windows(8).position(|w| w == b"\x1b[?1049h").unwrap() + 8;
            let end = cap.windows(8).rposition(|w| w == b"\x1b[?1049l").unwrap();
            while out.len() < bytes {
                out.extend_from_slice(&cap[start..end]);
            }
        }
        _ => {
            while out.len() < bytes {
                i += 1;
                match kind {
                    "plain" => {
                        out.extend_from_slice(b"12:00:00.");
                        out.extend_from_slice((i % 1000).to_string().as_bytes());
                        out.extend_from_slice(
                            b" [info] GET /api/users/1234/orders?page=2 - Sent 200 in 1.24ms request_id=F8k2b0c\r\n",
                        );
                    }
                    "color" => {
                        out.extend_from_slice(b"\x1b[36m12:00:00.");
                        out.extend_from_slice((i % 1000).to_string().as_bytes());
                        out.extend_from_slice(b"\x1b[0m \x1b[32m[info]\x1b[0m \x1b[1mGET\x1b[0m /api/users/\x1b[33m1234\x1b[0m - Sent \x1b[38;5;82m200\x1b[0m in \x1b[38;2;200;120;40m1.24ms\x1b[0m\r\n");
                    }
                    _ => {
                        out.extend_from_slice(
                            "ログ 出力 テスト — résumé naïve 中文字符 ✓ données ".as_bytes(),
                        );
                        out.extend_from_slice((i % 1000).to_string().as_bytes());
                        out.extend_from_slice(b"\r\n");
                    }
                }
            }
        }
    }
    out
}

fn mbps(bytes: usize, d: Duration) -> f64 {
    bytes as f64 / (1 << 20) as f64 / d.as_secs_f64()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mb: usize = args.first().and_then(|a| a.parse().ok()).unwrap_or(50);
    let rows: u16 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(50);
    let cols: u16 = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(200);
    let size = Size::new(rows, cols);
    println!("{mb} MB per workload, {rows}x{cols}, 10,000 rows of scrollback");
    println!(
        "{:<8} {:>14} {:>14} {:>16} {:>16}",
        "workload", "alacritty MB/s", "vt100 MB/s", "feed+snap MB/s", "snap/frame µs"
    );
    for kind in ["plain", "color", "utf8", "htop"] {
        let data = workload(kind, mb << 20);
        // alacritty through Emu, in 16 KiB slices as the session feeds it; vt100 (the
        // previous core), same slices. Interleaved, the median of five rounds.
        let nz = |n: u16| std::num::NonZeroU16::new(n.max(1)).unwrap();
        let (mut av, mut vv) = (Vec::new(), Vec::new());
        for _ in 0..5 {
            let mut e = Emu::new(size, 10_000);
            let t = Instant::now();
            for c in data.chunks(16 << 10) {
                e.feed(c);
            }
            av.push(t.elapsed());
            black_box(e.bytes_fed());
            let mut p = vt100::Parser::new(nz(rows), nz(cols), 10_000);
            let t = Instant::now();
            for c in data.chunks(16 << 10) {
                p.process(c);
            }
            vv.push(t.elapsed());
            black_box(p.screen().cursor_position());
        }
        av.sort();
        vv.sort();
        let (a, v) = (av[2], vv[2]);
        // Feed with a snapshot every 256 KiB (a frame's worth at ~15 MB/s), as the UI does
        // while output streams: the per-frame snapshot cost under load.
        let mut e = Emu::new(size, 10_000);
        let mut f = Frame::default();
        let mut snap = Duration::ZERO;
        let mut snaps = 0u32;
        let t = Instant::now();
        for (i, c) in data.chunks(16 << 10).enumerate() {
            e.feed(c);
            if i % 16 == 15 {
                let s = Instant::now();
                e.snapshot(&mut f);
                snap += s.elapsed();
                snaps += 1;
            }
        }
        let fs = t.elapsed();
        println!(
            "{:<8} {:>14.1} {:>14.1} {:>16.1} {:>16.1}",
            kind,
            mbps(data.len(), a),
            mbps(data.len(), v),
            mbps(data.len(), fs),
            snap.as_secs_f64() * 1e6 / snaps.max(1) as f64
        );
    }
    // Snapshot costs on a full screen of coloured text.
    let mut e = Emu::new(size, 10_000);
    e.feed(&workload("color", 1 << 20));
    let mut f = Frame::default();
    e.snapshot(&mut f);
    let n = 2000;
    let time = |e: &mut Emu, f: &mut Frame, prep: &dyn Fn(&mut Emu)| -> f64 {
        let mut total = Duration::ZERO;
        for _ in 0..n {
            prep(e);
            let t = Instant::now();
            black_box(e.snapshot(f));
            total += t.elapsed();
        }
        total.as_secs_f64() * 1e6 / n as f64
    };
    let scroll = time(&mut e, &mut f, &|e| {
        e.feed(b"\x1b[32mone more line\x1b[0m\r\n")
    });
    let one = time(&mut e, &mut f, &|e| e.feed(b"x\x08"));
    let idle = time(&mut e, &mut f, &|_| {});
    println!(
        "snapshot {rows}x{cols}: after a scroll (all rows) {scroll:.1} µs, one row {one:.2} µs, unchanged {idle:.2} µs"
    );
    let bytes: usize = f
        .rows
        .iter()
        .map(|r| r.text.capacity() + r.runs.capacity() * 20)
        .sum();
    println!(
        "frame buffers: {} KiB for {} rows",
        bytes / 1024,
        f.rows.len()
    );
}
