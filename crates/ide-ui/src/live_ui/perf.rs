//! `IRIDIS_PERF_LIVE`: the evaluate-and-trace demo driver (C-20), for screenshots and
//! demos. The window shows a real result to look at; the driver never quits.
//!
//! - `IRIDIS_PERF_LIVE=eval`: once the folder is trusted and its toolchain usable, open
//!   `IRIDIS_PERF_LIVE_FILE` (default the `phoenix` fixture's product controller), Run the
//!   app, wait for it, select the first `IRIDIS_PERF_LIVE_EXPR` in the file (default
//!   `Catalog.list_products()`) and Evaluate Selection. Rows `IRIDIS_PERF_LIVE_EXPAND`
//!   (`;`-separated, default `1`) of the value are expanded when it shows.
//! - `IRIDIS_PERF_LIVE=error`: the same with an expression that does not compile there
//!   (default `Catalog.get_product!(id)`: `id` is not bound).
//! - `IRIDIS_PERF_LIVE=trace`: Trace Calls on the function at line
//!   `IRIDIS_PERF_LIVE_LINE` (default 6, `index/2`), then `IRIDIS_PERF_LIVE_REQUESTS`
//!   (default 12) requests to `IRIDIS_PERF_LIVE_PATH` (default `/products`) 150 ms apart;
//!   call `IRIDIS_PERF_LIVE_SELECT` (default 7) is selected in the Calls panel, and with
//!   `IRIDIS_PERF_LIVE_POPOVER=1` the gutter popover opens.
//! - `IRIDIS_PERF_LIVE=untrusted`: in an untrusted folder, Evaluate Selection on the
//!   expression: the card says why nothing ran.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::OnceLock;

/// The driver's mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Eval,
    Error,
    Trace,
    Untrusted,
}

/// The mode from `IRIDIS_PERF_LIVE` (read once).
pub fn mode() -> Option<Mode> {
    static M: OnceLock<Option<Mode>> = OnceLock::new();
    *M.get_or_init(|| match std::env::var("IRIDIS_PERF_LIVE").ok()?.as_str() {
        "eval" => Some(Mode::Eval),
        "error" => Some(Mode::Error),
        "trace" => Some(Mode::Trace),
        "untrusted" => Some(Mode::Untrusted),
        _ => None,
    })
}

/// Where the driver is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Idle,
    /// The app is starting.
    Starting,
    /// The action was taken.
    Done,
}

thread_local! {
    static STAGE: Cell<Stage> = const { Cell::new(Stage::Idle) };
}

pub fn stage() -> Stage {
    STAGE.with(Cell::get)
}

pub fn set_stage(s: Stage) {
    STAGE.with(|c| c.set(s));
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The project-relative file.
pub fn file() -> PathBuf {
    PathBuf::from(
        var("IRIDIS_PERF_LIVE_FILE")
            .unwrap_or_else(|| "lib/shop_web/controllers/product_controller.ex".into()),
    )
}

/// The expression selected and evaluated.
pub fn expr(mode: Mode) -> String {
    var("IRIDIS_PERF_LIVE_EXPR").unwrap_or_else(|| match mode {
        Mode::Error => "Catalog.get_product!(id)".into(),
        _ => "Catalog.list_products()".into(),
    })
}

/// Value rows to expand.
pub fn expand() -> Vec<usize> {
    var("IRIDIS_PERF_LIVE_EXPAND")
        .unwrap_or_else(|| "1".into())
        .split(';')
        .filter_map(|s| s.trim().parse().ok())
        .collect()
}

/// The traced function's line (1-based).
pub fn line() -> u32 {
    var("IRIDIS_PERF_LIVE_LINE")
        .and_then(|v| v.parse().ok())
        .unwrap_or(6)
}

/// Requests sent while tracing.
pub fn requests() -> usize {
    var("IRIDIS_PERF_LIVE_REQUESTS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(12)
}

/// The request path.
pub fn path() -> String {
    var("IRIDIS_PERF_LIVE_PATH")
        .filter(|p| p.starts_with('/'))
        .unwrap_or_else(|| "/products".into())
}

/// The call selected in the Calls panel.
pub fn select() -> u64 {
    var("IRIDIS_PERF_LIVE_SELECT")
        .and_then(|v| v.parse().ok())
        .unwrap_or(7)
}

/// Open the gutter popover.
pub fn popover() -> bool {
    var("IRIDIS_PERF_LIVE_POPOVER").is_some_and(|v| v == "1")
}
