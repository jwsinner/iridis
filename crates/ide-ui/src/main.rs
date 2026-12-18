//! Iridis desktop app: the A-04 GPUI spike shell, grown into the first-session demo (ADR 0007).
//!
//! `ide-ui` holds no domain logic (tickets.md §4): walking, fuzzy matching, saving and toolchain
//! probing live in `ide-fs`, `ide-search` and `ide-mix`; the outline comes through the adapter
//! in [`outline::adapter`].

// Release builds on Windows are GUI-subsystem executables: no console window. Logs go to a
// file in the app-data directory instead (see `logging`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod editor;
mod file_tree;
mod languages;
mod logging;
mod outline;
mod paths;
mod perf;
mod picker;
mod status;
mod theme;
mod workspace;

use gpui_kit::*;

fn main() {
    perf::start();
    logging::init();
    log::info!("Iridis {} starting", env!("CARGO_PKG_VERSION"));

    let initial = paths::initial_folder(std::env::args_os().skip(1));
    log::info!("initial folder: {:?}", initial);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            languages::register();
            theme::init(cx);
            actions::init(cx);

            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(1360.), px(860.)), cx);
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Iridis".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(640.), px(400.))),
                app_id: Some("dev.iridis.Iridis".into()),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                perf::mark(perf::Phase::WindowOpened);
                cx.new(|cx| workspace::Workspace::new(initial, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
