//! Iridis desktop app: the A-04 GPUI spike shell, grown into the first-session demo (ADR 0007).
//!
//! `ide-ui` holds no domain logic (tickets.md §4): walking, fuzzy matching, saving and toolchain
//! probing live in `ide-fs`, `ide-search` and `ide-mix`; the outline comes through the adapter
//! in [`outline::adapter`].

// Release builds on Windows are GUI-subsystem executables: no console window. Logs go to a
// file in the app-data directory instead (see `logging`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app_browser;
mod assets;
mod change_preview;
mod debug_ui;
mod design;
mod diagnostics_ui;
mod diff_view;
mod editor;
mod exunit_ui;
mod file_tree;
mod floor;
mod fsws;
#[cfg(test)]
mod g9;
mod generators;
mod git_ui;
mod hex_ui;
mod iterate;
mod journey;
mod keymap;
mod languages;
mod learn_ui;
mod live_ui;
mod logging;
mod lsp;
#[cfg(target_os = "macos")]
mod macos;
mod macro_ui;
mod memory;
mod new_project;
mod nvim_import;
mod outline;
mod paths;
mod perf;
mod perf_edit;
mod phoenix_ui;
mod picker;
mod prefetch;
mod problems;
mod readable;
mod recovery;
mod refactor;
mod references;
mod runtime_ui;
mod search_panel;
mod services;
mod settings;
mod status;
mod suspect;
mod system_end;
mod terminal;
mod theme;
mod toolchain_ui;
mod trust;
mod vim;
mod whats_new;
mod windex;
mod window_fit;
mod workspace;

// Per-thread allocation counting for `assert_allocs!` in tests (no effect on other threads).
#[cfg(test)]
#[global_allocator]
static ALLOC: ide_perf::alloc::CountingAlloc = ide_perf::alloc::CountingAlloc::system();

use gpui_kit::*;

fn main() {
    // Before any thread (ADR 1061).
    let arenas = memory::limit_arenas();
    perf::start();
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|a| a == "--perf-floor") {
        floor::run();
        return;
    }
    // What a Finder/Dock launch lacks (macOS; nothing elsewhere): PATH entries the login
    // shell would have, and a UTF-8 locale. Set in this process so every process Iridis
    // starts inherits it (ADR 0370).
    let launch_env = ide_mix::launch_env::for_current_process();
    for (k, v) in launch_env.vars() {
        // SAFETY: no other thread exists yet (perf::start and the floor check spawn none,
        // and nothing below has run), so nothing reads the environment concurrently.
        unsafe { std::env::set_var(k, v) };
    }
    // Before any thread: a Finder launch gets 256 descriptors (ZED-23, ADR 1150).
    let nofile = ide_proc::raise_open_file_limit();
    logging::init();
    log::info!("Iridis {} starting", env!("CARGO_PKG_VERSION"));
    if let Some((before, after)) = nofile.filter(|(b, a)| b != a) {
        log::info!("open-file limit raised from {before} to {after}");
    }
    if arenas {
        log::info!("memory: malloc arenas limited to {}", memory::ARENA_MAX);
    }
    if !launch_env.is_empty() {
        log::info!(
            "launch environment: appended to PATH {:?}; LC_CTYPE {:?}",
            launch_env.added,
            launch_env.lc_ctype
        );
    }

    // The file a save leaves at its old name after the file moved goes to the trash, not
    // away (ADR 1400).
    ide_doc::set_stray_bin(ide_fs::delete::stray_to_trash);

    // A logout, `kill`, a container stop or the terminal closing: keep the work, then quit
    // (ADR 1300).
    let signals = system_end::install();

    let session = paths::Session::load();
    perf::mark(perf::Phase::SessionRead);
    let startup = paths::startup(args, session);
    log::info!(
        "initial folder: {:?}, files: {:?}",
        startup.folder,
        startup.files
    );
    // Window-independent startup work runs during UI init (ADR 0110): the recovery triage
    // (ADR 0152), and the project walk, outline and restored file. Highlighting needs no
    // preparation since P-05 (ADR 0330: no query compile; its tables take microseconds).
    let recovery = recovery::start();
    // One small file read (ADR 0130). Only a trusted folder's toolchain work starts here;
    // an untrusted one runs nothing (G9).
    let trust = trust::Store::open(startup.folder.as_deref());
    let token = startup.folder.as_deref().and_then(|r| trust.get(r));
    let prefetch = prefetch::start(&startup, token, trust::expert_consent(&trust));
    let trust: trust::Shared = std::sync::Arc::new(std::sync::Mutex::new(trust));

    assets::check_default_icons();
    let drivers = perf_edit::active()
        || perf::s2f_driver()
        || perf::app_driver()
        || perf::debug_driver()
        || macro_ui::driver::spec().is_some();
    // Where the window was at the last close (ZED-20; one small read). Measured and driven
    // runs open at the computed size, so their numbers and clicks do not depend on an
    // earlier run.
    let place = if whats_new::automated() {
        None
    } else {
        window_fit::load()
    };
    // A quit from the Dock, a logout or a restart asks first (ADR 1280).
    #[cfg(target_os = "macos")]
    macos::install_terminate_hook();
    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(move |cx| {
            perf::mark(perf::Phase::AppInit);
            // First: its quit hook runs before the ones that stop processes.
            system_end::init(signals, cx);
            gpui_kit::init(cx);
            languages::register();
            editor::elixir::init(cx);
            theme::init(cx);
            actions::init(cx);
            #[cfg(target_os = "macos")]
            macos::init(cx);

            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    workspace::quit_app(cx);
                }
            })
            .detach();

            // Fits the work area, frame included (ADR 0660); the last place, clamped to the
            // screens there are now (ADR 1157).
            let bounds = window_fit::initial_bounds(cx, place);
            let mut options = WindowOptions {
                // macOS: a unified title bar and toolbar (ADR 0453): the system title bar is
                // transparent and the toolbar draws under the traffic lights, which it owns
                // the drag and double-click of.
                titlebar: Some(TitlebarOptions {
                    title: Some("Iridis".into()),
                    appears_transparent: cfg!(target_os = "macos"),
                    traffic_light_position: cfg!(target_os = "macos")
                        .then_some(workspace::chrome::TRAFFIC_LIGHTS),
                }),
                app_owns_titlebar_drag: cfg!(target_os = "macos"),
                window_bounds: Some(bounds),
                window_min_size: Some(size(px(window_fit::MIN_W), px(window_fit::MIN_H))),
                app_id: Some("dev.iridis.Iridis".into()),
                ..Default::default()
            };
            if drivers {
                // Xvfb without a window manager never activates the window (ADR 0153); the
                // user saving a file, stepping, or typing in a macro is looking at an active,
                // uncapped window (ADRs 0275, 0472, 0557, 0583).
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
