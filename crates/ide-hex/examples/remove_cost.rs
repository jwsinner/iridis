//! Cost of planning a removal (C-15) on a real project, for docs/perf/c-15-remove-dep.md:
//! `plan_remove` (parse, analyse, delete, re-parse to check), the lock prediction
//! (`ProjectDeps::load` + `removal_effect`), and the usage check (`dep_modules`,
//! `project_files`, `find_usages`) over an index built as the GUI's worker builds it.
//!
//! ```sh
//! cargo run --release -p ide-hex --example remove_cost -- <mix project> [iterations] [dep…]
//! ```

use std::path::PathBuf;
use std::time::Instant;

use ide_hex::RemoveOutcome;
use ide_hex::lock::ProjectDeps;
use ide_hex::planner::{plan_remove, targets};
use ide_hex::usage::{Scope, dep_modules, find_usages, project_files};
use ide_mix::project::files;

fn pct(v: &mut [f64], p: usize) -> f64 {
    v.sort_by(f64::total_cmp);
    v[(v.len() * p / 100).min(v.len() - 1)]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("project dir"));
    let n: usize = args.next().map_or(50, |a| a.parse().unwrap());
    let mut deps: Vec<String> = args.collect();
    let model = files::detect(&root);
    let ts = targets(&model);
    let mix_exs = ts[0].mix_exs.clone();
    let text = std::fs::read_to_string(&mix_exs).unwrap();
    let t = Instant::now();
    let index = ide_index::index_workspace(&root, &ide_index::IndexOptions::default()).unwrap();
    println!(
        "index (cold, for the check): {} files, {:.0} ms",
        index.table.files().len(),
        t.elapsed().as_secs_f64() * 1e3
    );
    let pd = ProjectDeps::load(&model);
    if deps.is_empty() {
        deps = vec![
            "jason".into(),
            "phoenix".into(),
            "plug".into(),
            "mox".into(),
        ];
    }
    println!(
        "{:<18} {:>10} {:>10} {:>10} {:>10} {:>8} {:>7} {:>6}",
        "dep", "plan p50", "plan p95", "lock p95", "usage p50", "usage p95", "refs", "files"
    );
    for dep in &deps {
        let (mut plan, mut lock, mut usage) = (Vec::new(), Vec::new(), Vec::new());
        let mut report = None;
        let mut effect = None;
        for _ in 0..n {
            let t = Instant::now();
            let out = plan_remove(&text, dep).unwrap();
            plan.push(t.elapsed().as_secs_f64() * 1e3);
            assert!(matches!(out, RemoveOutcome::Edit { .. }), "{dep}: {out:?}");
            let t = Instant::now();
            let pd2 = ProjectDeps::load(&model);
            effect = Some(pd2.removal_effect(0, dep));
            lock.push(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            let mods = dep_modules(Some(&index.table), &root.join("deps").join(dep), dep);
            let t1 = t.elapsed();
            let files = project_files(Some(&index.table), &root, &Scope::of(&model, &ts[0]));
            let t2 = t.elapsed();
            report = Some((find_usages(&files, &mods, 5), mods.len(), files.len()));
            usage.push(t.elapsed().as_secs_f64() * 1e3);
            if std::env::var_os("PROF").is_some() {
                eprintln!(
                    "mods {:?} files {:?} find {:?}",
                    t1,
                    t2 - t1,
                    t.elapsed() - t2
                );
            }
        }
        let (r, nmods, nfiles) = report.unwrap();
        println!(
            "{dep:<18} {:>8.2}ms {:>8.2}ms {:>8.2}ms {:>8.2}ms {:>7.2}ms {:>7} {:>6}   ({nmods} modules, {nfiles} project files)",
            pct(&mut plan, 50),
            pct(&mut plan, 95),
            pct(&mut lock, 95),
            pct(&mut usage, 50),
            pct(&mut usage, 95),
            r.count,
            r.files,
        );
        let e = effect.unwrap();
        println!(
            "    lock: stays={} required_by={:?} leaves={:?}",
            e.stays_locked(),
            e.required_by,
            e.leaves_lock
        );
        for s in r.sites.iter().take(3) {
            println!(
                "    {}:{} {}",
                s.path.strip_prefix(&root).unwrap_or(&s.path).display(),
                s.line + 1,
                s.text
            );
        }
    }
    let _ = pd;
}
