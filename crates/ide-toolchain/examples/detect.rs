//! Times toolchain detection as the IDE runs it for a restricted (untrusted) project: the
//! ADR 0051 resolution with the `~/.elixir-install` fallback (files only), the version
//! files, the platform, and the doctor's report. For docs/perf/c-14-toolchain.md and the
//! proposed `toolchain.detect` budget (ADR 0384).
//!
//! `cargo run --release -p ide-toolchain --example detect -- <project> [runs]`
//! (`HOME`, `PATH` and `IRIDIS_TOOLCHAIN_ROOT` as for the IDE).

use std::time::{Duration, Instant};

use ide_mix::HostEnv;
use ide_mix::toolchain::Request;
use ide_toolchain::{Layout, Requested, doctor, platform};

fn main() {
    let mut args = std::env::args().skip(1);
    let project = std::path::PathBuf::from(args.next().expect("usage: detect <project> [runs]"));
    let runs: usize = args.next().map_or(200, |n| n.parse().expect("runs"));
    let sup = ide_proc::Supervisor::new();
    let (mut resolve, mut report) = (Vec::new(), Vec::new());
    let mut last = String::new();
    for _ in 0..runs {
        let t = Instant::now();
        let env = HostEnv::current();
        let layout = Layout::from_env(&env);
        let mut req = Request::untrusted(&project);
        req.env = env.clone();
        let tc = ide_toolchain::resolve::resolve(&sup, &req, layout.as_ref());
        assert_eq!(tc.spawned, 0, "untrusted detection spawned a process");
        resolve.push(t.elapsed());
        let t = Instant::now();
        let installs = layout.as_ref().map(Layout::discover).unwrap_or_default();
        let requested = Requested::discover(Some(&project), &env);
        let platform = platform::current();
        let r = doctor::report(&doctor::Input {
            toolchain: &tc,
            installs: &installs,
            layout: layout.as_ref(),
            requested: &requested,
            platform: &platform,
        });
        report.push(t.elapsed());
        last = format!("{} — {}", tc.summary(), r.headline);
    }
    println!("{last}");
    for (name, v) in [
        ("resolve (incl. fallback)", &mut resolve),
        ("doctor report", &mut report),
    ] {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let first = v[0];
        v.sort();
        println!(
            "{name}: first {:.3} ms, p50 {:.3} ms, p95 {:.3} ms, max {:.3} ms (n={runs})",
            ms(first),
            ms(v[v.len() / 2]),
            ms(v[v.len() * 95 / 100]),
            ms(v[v.len() - 1])
        );
    }
}
