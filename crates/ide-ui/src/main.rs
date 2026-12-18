//! Iridis desktop app: the A-04 GPUI spike shell, grown into the first-session demo (ADR 0007).
//!
//! `ide-ui` holds no domain logic (tickets.md §4): walking, fuzzy matching, saving and toolchain
//! probing live in `ide-fs`, `ide-search` and `ide-mix`; the outline comes through the adapter
//! in [`outline::adapter`].

// Release builds on Windows are GUI-subsystem executables: no console window. Logs go to a
// file in the app-data directory instead (see `logging`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod assets;
mod diff_view;
mod editor;
mod exunit_ui;
mod file_tree;
mod floor;
mod fsws;
#[cfg(test)]
mod g9;
mod git_ui;
mod hex_ui;
mod languages;
mod logging;
mod lsp;
mod outline;
mod paths;
mod perf;
mod perf_edit;
mod picker;
mod prefetch;
mod problems;
mod recovery;
mod references;
mod search_panel;
mod services;
mod settings;
mod status;
mod theme;
mod trust;
mod workspace;

// Per-thread allocation counting for `assert_allocs!` in tests (no effect on other threads).
#[cfg(test)]
#[global_allocator]
static ALLOC: ide_perf::alloc::CountingAlloc = ide_perf::alloc::CountingAlloc::system();

use gpui_kit::*;

fn main() {
    perf::start();
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|a| a == "--perf-floor") {
        let file = args
            .nth(1)
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        floor::run(file);
        return;
    }
    logging::init();
    log::info!("Iridis {} starting", env!("CARGO_PKG_VERSION"));

    let session = paths::Session::load();
    perf::mark(perf::Phase::SessionRead);
    let startup = paths::startup(args, session);
    log::info!(
        "initial folder: {:?}, files: {:?}",
        startup.folder,
        startup.files
    );
    // Window-independent startup work runs during UI init (ADR 0110): the Elixir highlight
    // queries (~80 ms to compile, ADR 0150), the recovery triage (ADR 0152), and the
    // project walk, outline and restored file.
    let _ = std::thread::Builder::new()
        .name("iridis-queries".into())
        .spawn(ide_index::prepare_highlighting);
    let recovery = recovery::start();
    // One small file read (ADR 0130). Only a trusted folder's toolchain work starts here;
    // an untrusted one runs nothing (G9).
    let trust = trust::Store::open(startup.folder.as_deref());
    let token = startup.folder.as_deref().and_then(|r| trust.get(r));
    let prefetch = prefetch::start(&startup, token, trust::expert_consent(&trust));
    let trust: trust::Shared = std::sync::Arc::new(std::sync::Mutex::new(trust));

    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(move |cx| {
            perf::mark(perf::Phase::AppInit);
            gpui_kit::init(cx);
            languages::register();
            editor::elixir::init(cx);
            theme::init(cx);
            actions::init(cx);

            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(1360.), px(860.)), cx);
            let mut options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Iridis".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(640.), px(400.))),
                app_id: Some("dev.iridis.Iridis".into()),
                ..Default::default()
            };
            if perf_edit::active() || perf::s2f_driver() {
                // Xvfb without a window manager never activates the window (ADR 0153); the
                // user saving a file is looking at an active, uncapped window (ADR 0275).
                options.inactive_frame_interval = None;
            }
            gpui_kit::open_window(options, cx, move |window, cx| {
                perf::mark(perf::Phase::WindowOpened);
                cx.new(|cx| {
                    workspace::Workspace::new(startup, trust, prefetch, recovery, window, cx)
                })
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
