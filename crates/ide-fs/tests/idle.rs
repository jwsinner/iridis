//! An open, idle project costs no wakeups in ide-fs's threads (ZED-22, ADR 1158). Its own
//! test binary, so no other test's watcher threads are counted.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

/// Context switches of this process's threads whose name starts with `prefix` (Linux).
#[cfg(target_os = "linux")]
fn switches(prefix: &str) -> (usize, u64) {
    let mut threads = 0;
    let mut total = 0;
    for t in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        let comm = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
        if !comm.trim_end().starts_with(prefix) {
            continue;
        }
        threads += 1;
        let status = std::fs::read_to_string(t.path().join("status")).unwrap_or_default();
        for l in status.lines() {
            if let Some(v) = l
                .strip_prefix("voluntary_ctxt_switches:")
                .or_else(|| l.strip_prefix("nonvoluntary_ctxt_switches:"))
            {
                total += v.trim().parse::<u64>().unwrap_or(0);
            }
        }
    }
    (threads, total)
}

/// Main's debounce thread woke every 100 ms with nothing to do: about 20 wakeups in 2 s
/// (measured: 20). Now it blocks until an event comes, and the workspace thread already
/// did: at most a couple of stray wakeups.
#[cfg(target_os = "linux")]
#[test]
fn an_idle_workspace_does_not_wake_up() {
    use std::time::Duration;
    let d = common::TempDir::new();
    std::fs::create_dir_all(d.path().join("lib")).unwrap();
    std::fs::write(d.path().join("lib/a.ex"), "x").unwrap();
    let ws = ide_fs::service::FsWorkspace::open(
        d.path(),
        ide_fs::WalkOptions::default(),
        ide_fs::watch::WatchConfig::default(),
        || {},
    );
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while !matches!(
        ws.recv_timeout(Duration::from_millis(25)),
        Some(ide_fs::service::WorkspaceEvent::Tree(_))
    ) {
        assert!(std::time::Instant::now() < end, "no tree");
    }
    std::thread::sleep(Duration::from_millis(500));
    let (threads, before) = switches("ide-fs");
    assert!(
        threads >= 2,
        "the workspace and debounce threads: {threads}"
    );
    std::thread::sleep(Duration::from_secs(2));
    let (_, after) = switches("ide-fs");
    let woke = after - before;
    assert!(woke <= 3, "ide-fs threads woke {woke} times in 2 s of idle");
    // Stopping still works without the poll: drop joins both threads promptly.
    let t = std::time::Instant::now();
    drop(ws);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
}
