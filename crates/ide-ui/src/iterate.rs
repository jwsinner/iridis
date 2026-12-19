//! Pieces of the fast iteration loop (C-10; ADRs 0470–0473) shared by the CONSOLE, the
//! TERMINAL panel and the workspace: what the output readers and Mix's compile listener
//! send to the UI thread, the readers' output tap, and the reload badge.
//!
//! Everything a running session prints passes through an [`OutputTap`] on its reader thread
//! ([`ide_mix::reload::OutputWatch`]: a byte loop with no allocation per chunk); only the
//! rare lines that matter (compile start and errors, IEx's `recompile` answer) become
//! messages to the UI. Mix's compile notifications arrive on the listener's thread
//! (`ide_runtime::mix_events`). Both go through one unbounded channel that a single
//! workspace task drains, so nothing polls.

use std::time::Instant;

use crate::design::TypeScale as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use ide_mix::reload::{Level, OutputEvent, OutputWatch, Status};
use ide_runtime::mix_events::Received;

/// Which running session a message is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionKey {
    /// The RUNTIME's run (Run, Run Plain, Run in IEx), by its serial.
    Runtime(u64),
    /// A TERMINAL tab running a run configuration, by tab id.
    Terminal(u64),
}

/// A message for the workspace's iteration task.
pub enum Incoming {
    /// A compile notification from Mix.
    Mix(Received),
    /// A session printed something that matters for reloading.
    Output(SessionKey, OutputEvent, Instant),
}

/// The sending side, handed to the services that start sessions.
pub type Sink = async_channel::Sender<Incoming>;

/// Watches one output stream of a session (call [`OutputTap::feed`] with each chunk on the
/// reader thread).
pub struct OutputTap {
    key: SessionKey,
    watch: OutputWatch,
    found: Vec<OutputEvent>,
    tx: Sink,
}

impl OutputTap {
    /// A tap for `key`'s output sending to `tx`.
    pub fn new(key: SessionKey, tx: Sink) -> OutputTap {
        OutputTap {
            key,
            watch: OutputWatch::default(),
            found: Vec::new(),
            tx,
        }
    }

    /// One chunk of output.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.watch.feed(chunk, &mut self.found);
        if self.found.is_empty() {
            return;
        }
        let now = Instant::now();
        for e in self.found.drain(..) {
            let _ = self.tx.try_send(Incoming::Output(self.key, e, now));
        }
    }
}

/// The badge for a session's reload state (empty when there is nothing to say): one line of
/// small text in the state's colour, the full sentence as its tooltip.
pub fn badge(id: impl Into<ElementId>, status: &Status, cx: &App) -> AnyElement {
    if status.level == Level::Idle || status.badge.is_empty() {
        return div().into_any_element();
    }
    let theme = cx.theme();
    let color = match status.level {
        Level::Idle | Level::Busy => theme.muted_foreground,
        Level::Pending => theme.warning,
        Level::Ok => theme.success,
        Level::Error => theme.danger,
    };
    let detail: SharedString = status.detail.clone().into();
    div()
        .id(id)
        .flex_none()
        .text_caption()
        .text_color(color)
        .child(SharedString::from(status.badge.clone()))
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
        })
        .into_any_element()
}
