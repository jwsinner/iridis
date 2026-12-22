//! End-to-end check of the recorder and the exported trace file. The recorder is
//! process-global, so this binary has a single test.

use ide_perf::trace::{self, TraceConfig};
use ide_perf::{Phase, PhaseSet};

#[test]
fn records_and_exports_chrome_trace() {
    let mut name = String::from("ide-perf-trace-");
    name.push_str(&std::process::id().to_string());
    let dir = std::env::temp_dir().join(name);
    let out = dir.join("t.json");
    assert!(!trace::is_enabled());
    assert!(
        !trace::write_json(&mut Vec::new()).unwrap(),
        "nothing before start"
    );
    trace::record(Phase::FirstFrame); // before start: ignored
    let launch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64
        - 5_000_000;
    assert!(trace::start(TraceConfig {
        output: Some(out.clone()),
        launch_unix_ns: Some(launch),
        exit_after: PhaseSet::of(&[Phase::FileVisible, Phase::ToolchainResolveEnd]),
        process_name: "trace \"test\"".into(),
    }));
    assert!(!trace::start(TraceConfig {
        output: Some(dir.join("other.json")),
        launch_unix_ns: None,
        exit_after: PhaseSet::EMPTY,
        process_name: String::new(),
    }));
    assert!(trace::writes_file());
    assert!(trace::launch_to_start_ns().is_some_and(|ns| ns >= 5_000_000));
    trace::record(Phase::FirstFrame);
    std::thread::spawn(|| trace::record(Phase::WorkspaceRestored))
        .join()
        .unwrap();
    assert!(!trace::finish_if(Phase::FirstFrame));
    trace::record(Phase::ToolchainResolveStart);
    trace::record(Phase::FileVisible);
    // Not every exit phase reached yet.
    assert!(!trace::finish_if(Phase::FileVisible));
    assert!(!out.exists());
    trace::record(Phase::ToolchainResolveEnd);
    assert!(trace::finish_if(Phase::ToolchainResolveEnd));
    // Written once; later calls still say "stop".
    assert!(trace::finish_if(Phase::FileVisible));
    let marks = trace::first_marks();
    assert!(marks[Phase::FileVisible.id() as usize].is_some());
    assert!(marks[Phase::ExpertReady.id() as usize].is_none());

    let snap = trace::snapshot();
    let phases: Vec<Phase> = snap.events.iter().map(|e| e.phase).collect();
    assert_eq!(
        phases,
        [
            Phase::ProcessStart,
            Phase::FirstFrame,
            Phase::WorkspaceRestored,
            Phase::ToolchainResolveStart,
            Phase::FileVisible,
            Phase::ToolchainResolveEnd,
        ]
    );
    assert_eq!(snap.events[0].tid, 1);
    assert_eq!(snap.events[2].tid, 2);
    assert!(snap.events.windows(2).all(|w| w[0].ts_ns <= w[1].ts_ns));

    let text = std::fs::read_to_string(&out).unwrap();
    // The same trace, written to any writer (Help → Export Diagnostics).
    let mut exported = Vec::new();
    assert!(trace::write_json(&mut exported).unwrap());
    assert_eq!(String::from_utf8(exported).unwrap(), text);
    assert!(text.contains(r#""zero":"launch""#), "{text}");
    assert!(text.contains(r#""name":"launch""#));
    assert!(text.contains(r#""name":"editor.file_visible""#));
    assert!(text.contains(r#""metric":"ttw.s1""#));
    assert!(text.contains(r#""name":"trace \"test\"""#));
    assert!(text.contains(r#""version":"2""#));
    let span = text
        .lines()
        .find(|l| l.contains(r#""name":"toolchain.resolve""#))
        .unwrap_or_else(|| panic!("no toolchain span in {text}"));
    assert!(
        span.contains(r#""ph":"X""#) && span.contains("dur_ns"),
        "{span}"
    );
    // Process start is after the (simulated) launch 5 ms earlier.
    let start_line = text.lines().find(|l| l.contains("process.start")).unwrap();
    let ts_ns: u64 = start_line
        .split("\"ts_ns\":")
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(ts_ns >= 5_000_000, "{start_line}");
    std::fs::remove_dir_all(&dir).unwrap();
}
