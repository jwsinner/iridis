//! The state inspector pane (RT-03, E-03 GUI; ADR 0344): one explicit snapshot at a time,
//! decoded off the UI thread, drawn lazily as [`TermView`] rows.
//!
//! The request is polled on the background executor (a short back-off timer, not a thread
//! blocked in `wait`), so a new request or closing the run can cancel it at once: dropping
//! the [`PendingReply`] cancels it in the helper. The answer is decoded and turned into a
//! view there; the UI thread only swaps the view in, toggles rows and renders the visible
//! ones. Part fetches (cut subterms, next pages) work the same way and are stitched in
//! with [`TermView::attach`]. Snapshots are never logged or persisted.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_runtime::helper::inspect::{InspectError, TermView};
use ide_runtime::helper::{PendingReply, RuntimeError, StateOptions, StateSnapshot, Target};

use super::RuntimeService;

/// What is inspected.
#[derive(Clone, Debug)]
pub struct InspectTarget {
    /// `OtpLab.Config <0.250.0>`.
    pub label: SharedString,
    pub target: Target,
}

/// The pane's state.
#[derive(Default)]
pub enum PaneState {
    #[default]
    Idle,
    Loading {
        since: Instant,
    },
    Ready(TermView),
    Failed(InspectError),
}

/// See the module docs.
#[derive(Default)]
pub struct InspectorPane {
    pub target: Option<InspectTarget>,
    pub state: PaneState,
    pub opts: StateOptions,
    cancel: Option<Arc<AtomicBool>>,
    part_cancel: Option<Arc<AtomicBool>>,
    /// The row whose part is being fetched.
    pub fetching: Option<usize>,
    /// Why the last part fetch failed, under its row.
    pub part_error: Option<(usize, InspectError)>,
    /// Request to view.
    pub latency: Option<Duration>,
    generation: u64,
}

impl InspectorPane {
    /// Cancels requests in flight (their replies are dropped, which cancels them in the
    /// helper).
    pub fn cancel(&mut self) {
        for c in [self.cancel.take(), self.part_cancel.take()]
            .into_iter()
            .flatten()
        {
            c.store(true, Ordering::Relaxed);
        }
        self.fetching = None;
    }

    /// The view, when ready.
    pub fn view(&self) -> Option<&TermView> {
        match &self.state {
            PaneState::Ready(v) => Some(v),
            _ => None,
        }
    }
}

/// Polls `p` until it answers or `cancel` is set (then drops it: cancelled in the helper).
async fn polled<T>(
    mut p: PendingReply<T>,
    cancel: Arc<AtomicBool>,
    ex: BackgroundExecutor,
) -> Option<Result<T, RuntimeError>> {
    let mut wait = Duration::from_micros(500);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(r) = p.poll() {
            return Some(r);
        }
        ex.timer(wait).await;
        wait = (wait * 2).min(Duration::from_millis(8));
    }
}

impl RuntimeService {
    /// "Inspect State" (explicit user action): snapshots `target` with `opts` (cancels the
    /// previous request). `opts.confirm` is "Snapshot anyway"; `opts.unmask` is "Reveal".
    pub fn inspect(&mut self, target: InspectTarget, opts: StateOptions, cx: &mut Context<Self>) {
        let ins = &mut self.inspector;
        ins.cancel();
        ins.part_error = None;
        ins.generation += 1;
        let generation = ins.generation;
        ins.opts = opts;
        ins.target = Some(target.clone());
        let Some(client) = self.client() else {
            self.inspector.state = PaneState::Failed(InspectError::Disconnected);
            cx.notify();
            return;
        };
        let started = Instant::now();
        self.inspector.state = PaneState::Loading { since: started };
        let p = match client.state(&target.target, &opts) {
            Ok(p) => p,
            Err(e) => {
                self.inspector.state =
                    PaneState::Failed(InspectError::from_runtime(e, opts.timeout));
                cx.notify();
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.inspector.cancel = Some(cancel.clone());
        let ex = cx.background_executor().clone();
        let task = cx.background_spawn(async move {
            polled(p, cancel, ex).await.map(|r| r.map(TermView::new))
        });
        cx.notify();
        // "Loading" appears only after 100 ms (fast answers never flash it).
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let Some(r) = task.await else { return };
            this.update(cx, |this, cx| {
                let ins = &mut this.inspector;
                if ins.generation != generation {
                    return;
                }
                ins.cancel = None;
                ins.latency = Some(started.elapsed());
                ins.state = match r {
                    Ok(view) => PaneState::Ready(view),
                    Err(e) => PaneState::Failed(InspectError::from_runtime(e, opts.timeout)),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Expands or collapses inspector row `i`.
    pub fn inspect_toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if let PaneState::Ready(v) = &mut self.inspector.state {
            v.toggle(i);
            self.inspector.part_error = None;
            cx.notify();
        }
    }

    /// "Expand all" (bounded by the view's row limit).
    pub fn inspect_expand_all(&mut self, cx: &mut Context<Self>) {
        if let PaneState::Ready(v) = &mut self.inspector.state {
            v.expand_all();
            cx.notify();
        }
    }

    /// Loads the cut subterm or the next page of row `i`.
    pub fn inspect_fetch(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(client) = self.client() else { return };
        let ins = &mut self.inspector;
        if ins.fetching.is_some() {
            return;
        }
        let (Some(target), PaneState::Ready(view)) = (&ins.target, &ins.state) else {
            return;
        };
        let Some(req) = view.fetch_request(i) else {
            return;
        };
        let opts = ins.opts;
        let p = match client.state_at(&target.target, &opts, &req.path, req.offset) {
            Ok(p) => p,
            Err(e) => {
                ins.part_error = Some((i, InspectError::from_runtime(e, opts.timeout)));
                cx.notify();
                return;
            }
        };
        ins.part_error = None;
        ins.fetching = Some(i);
        let generation = ins.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        ins.part_cancel = Some(cancel.clone());
        let ex = cx.background_executor().clone();
        let task = cx.background_spawn(async move { polled(p, cancel, ex).await });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let Some(r) = task.await else { return };
            this.update(cx, |this, cx| {
                let ins = &mut this.inspector;
                if ins.generation != generation {
                    return;
                }
                ins.fetching = None;
                ins.part_cancel = None;
                match (r, &mut ins.state) {
                    (Ok(part), PaneState::Ready(view)) => attach(view, &req, part),
                    (Err(e), _) => {
                        ins.part_error = Some((i, InspectError::from_runtime(e, opts.timeout)))
                    }
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn attach(
    view: &mut TermView,
    req: &ide_runtime::helper::inspect::FetchRequest,
    part: StateSnapshot,
) {
    view.attach(req, part);
}

/// The text of an [`InspectError`] (spec RT-03: timeout and unavailable states).
pub fn error_text(e: &InspectError) -> String {
    match e {
        InspectError::Timeout(d) => format!(
            "Timed out after {} s: the process is busy (sys:get_state did not answer)",
            d.as_secs_f64()
        ),
        InspectError::ProcessExited => "The process exited".to_owned(),
        InspectError::NotSupported(m) => {
            format!("Not supported: not a gen_server, gen_statem, gen_event or supervisor ({m})")
        }
        InspectError::TooLarge { memory, limit } => format!(
            "Too large: the process uses {} (limit {}); a snapshot copies its state",
            super::rows::bytes_text(*memory),
            super::rows::bytes_text(*limit)
        ),
        InspectError::StateChanged => {
            "The state changed since the snapshot: inspect it again".to_owned()
        }
        InspectError::Disconnected => "The runtime helper is not connected".to_owned(),
        InspectError::Failed(m) => m.clone(),
    }
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn error_texts() {
        assert_eq!(
            error_text(&InspectError::Timeout(Duration::from_secs(2))),
            "Timed out after 2 s: the process is busy (sys:get_state did not answer)"
        );
        assert!(
            error_text(&InspectError::TooLarge {
                memory: 80_000_000,
                limit: 64 << 20
            })
            .contains("80.0 MB")
        );
        assert_eq!(
            error_text(&InspectError::ProcessExited),
            "The process exited"
        );
    }
}
