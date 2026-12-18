//! Wall-clock throughput and latency over real loopback TCP (criterion; run with
//! `cargo xtask bench wall`, authoritative only on the reserved-core runner,
//! perf/machines.md). The Rust test client plays the child. Floors and ratios:
//! `docs/perf/a-11a-channel.md`.
//!
//! - `events_10k_200b`: the child writes 10,000 EVENTs of 200 bytes (one `write` each, as
//!   `gen_tcp:send/2` does); the host receives and recycles all of them.
//! - `request_small`: host REQUEST → child RESPONSE of 16 bytes, round trip.
//! - `response_1mib`: host REQUEST → child RESPONSE of 1 MiB (spec §8.8.2's total response
//!   bound), round trip.
//! - `events_10k_200b_batched`: as `events_10k_200b`, but the child batches frames into
//!   64 KiB writes, isolating the host's per-event cost from the child's syscalls.
//!
//! The `floor` group measures the same transfers with raw sockets and no framing, threads or
//! queues (the hardware/OS floor on this machine): `memcpy_1mib`, `rtt_16b`, `rtt_1mib`,
//! `writes_10k_220b` (10,000 separate writes) and `writes_2mib_batched`.

#![allow(missing_docs)]

use std::hint::black_box;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use ide_runtime::channel::client::{ClientOptions, TestClient};
use ide_runtime::channel::{ChannelConfig, Flags, Incoming, Kind, Listener};

const T: Duration = Duration::from_secs(10);
const EVENTS: u64 = 10_000;

fn child(mut c: TestClient) {
    let big = vec![0x5au8; 1 << 20];
    let small = [0x11u8; 16];
    let event = [0x22u8; 200];
    while let Ok(Some(h)) = c.recv() {
        match (h.kind, h.method) {
            (Kind::Request, 1) => c.respond(h.id, Flags::NONE, &small).unwrap(),
            (Kind::Request, 2) => c.respond(h.id, Flags::NONE, &big).unwrap(),
            (Kind::Event, 3) => {
                for _ in 0..EVENTS {
                    c.event(4, &event).unwrap();
                }
            }
            (Kind::Event, 5) => {
                for i in 0..EVENTS {
                    c.queue(Kind::Event, Flags::NONE, 4, 0, &event).unwrap();
                    if i % 256 == 255 {
                        c.flush().unwrap();
                    }
                }
                c.flush().unwrap();
            }
            (Kind::Detach, _) => {
                let _ = c.detach(0);
                return;
            }
            _ => {}
        }
    }
}

fn bench(cr: &mut Criterion) {
    let listener = Listener::bind(ChannelConfig::default()).unwrap();
    let [(_, port), (_, token)] = listener.env_vars();
    let port: u16 = port.parse().unwrap();
    let opts = ClientOptions::default();
    let c = TestClient::connect(port, &token, &opts).unwrap();
    let child = thread::spawn(move || child(c));
    let conn = listener.accept(T).unwrap();

    let mut g = cr.benchmark_group("channel");
    g.throughput(Throughput::Elements(EVENTS));
    g.bench_function("events_10k_200b", |b| {
        b.iter(|| {
            conn.notify(3, b"").unwrap();
            for _ in 0..EVENTS {
                match conn.recv_timeout(T).unwrap() {
                    Incoming::Event(m) => conn.recycle(black_box(m)),
                    o => panic!("{o:?}"),
                }
            }
        })
    });
    g.bench_function("events_10k_200b_batched", |b| {
        b.iter(|| {
            conn.notify(5, b"").unwrap();
            for _ in 0..EVENTS {
                match conn.recv_timeout(T).unwrap() {
                    Incoming::Event(m) => conn.recycle(black_box(m)),
                    o => panic!("{o:?}"),
                }
            }
        })
    });
    g.throughput(Throughput::Elements(1));
    g.bench_function("request_small", |b| {
        b.iter(|| black_box(conn.request(1, b"ping", T).unwrap().wait().unwrap()))
    });
    g.throughput(Throughput::Bytes(1 << 20));
    g.bench_function("response_1mib", |b| {
        b.iter(|| black_box(conn.request(2, b"", T).unwrap().wait().unwrap()))
    });
    g.finish();
    let _ = conn.detach(0, T);
    let _ = child.join();
}

fn pair() -> (TcpStream, TcpStream) {
    let l = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
    let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (b, _) = l.accept().unwrap();
    a.set_nodelay(true).unwrap();
    b.set_nodelay(true).unwrap();
    (a, b)
}

/// Raw-socket peer: on each 1-byte command, sends the corresponding reply.
fn raw_peer(mut s: TcpStream) {
    let big = vec![0x5au8; 1 << 20];
    let small = [0x11u8; 16];
    let event = [0x22u8; 220];
    let batch = vec![0x22u8; 220 * EVENTS as usize];
    let mut cmd = [0u8; 1];
    while s.read_exact(&mut cmd).is_ok() {
        match cmd[0] {
            1 => s.write_all(&small).unwrap(),
            2 => s.write_all(&big).unwrap(),
            3 => {
                for _ in 0..EVENTS {
                    s.write_all(&event).unwrap();
                }
            }
            4 => {
                for chunk in batch.chunks(64 * 1024) {
                    s.write_all(chunk).unwrap();
                }
            }
            _ => return,
        }
    }
}

fn floor(cr: &mut Criterion) {
    let (mut host, peer) = pair();
    let t = thread::spawn(move || raw_peer(peer));
    let mut buf = vec![0u8; 1 << 20];
    let mut rx = vec![0u8; 64 * 1024];
    let mut g = cr.benchmark_group("floor");
    g.throughput(Throughput::Bytes(1 << 20));
    let src = vec![0x5au8; 1 << 20];
    g.bench_function("memcpy_1mib", |b| {
        b.iter(|| {
            buf.copy_from_slice(black_box(&src));
            black_box(&buf);
        })
    });
    g.throughput(Throughput::Elements(1));
    g.bench_function("rtt_16b", |b| {
        b.iter(|| {
            host.write_all(&[1]).unwrap();
            host.read_exact(&mut buf[..16]).unwrap();
        })
    });
    g.throughput(Throughput::Bytes(1 << 20));
    g.bench_function("rtt_1mib", |b| {
        b.iter(|| {
            host.write_all(&[2]).unwrap();
            host.read_exact(&mut buf).unwrap();
        })
    });
    g.throughput(Throughput::Elements(EVENTS));
    for (name, cmd) in [("writes_10k_220b", 3u8), ("writes_2mib_batched", 4u8)] {
        g.bench_function(name, |b| {
            b.iter(|| {
                host.write_all(&[cmd]).unwrap();
                let mut left = 220 * EVENTS as usize;
                while left > 0 {
                    let n = host.read(&mut rx[..left.min(64 * 1024)]).unwrap();
                    left -= n;
                }
            })
        });
    }
    g.finish();
    host.write_all(&[0]).unwrap();
    let _ = t.join();
}

criterion_group!(benches, bench, floor);
criterion_main!(benches);
