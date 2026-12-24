//! The threads that feed a readable view (O-01; ADR 0801). Recognition never runs on the
//! UI thread, and never on the console's reader threads either: their append cost stays
//! what it was (the console's `LogBuf` push is unchanged).
//!
//! - [`LogFeed`]: the run console. The view, woken by the reader threads as before, kicks
//!   it; it copies the console's new settled lines (complete, and out of a redraw's reach;
//!   ADR 1161) and pushes them into the model.
//! - [`BytesFeed`]: a job's output, generator output, pasted text: bytes or lines sent to it.
//! - [`HandlerFeed`]: an instrumented run's Logger handler (ADR 0797): long-polls LOG_READ
//!   and pushes the records, which give the entries their structure.
//!
//! Each wakes the view through a bounded(1) channel after a batch, so a flood costs one
//! redraw per batch, not per line.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ide_output::clean::Splitter;
use ide_output::handler::Record;
use ide_runtime::helper::RuntimeClient;

use super::model::{BATCH, Shared, lock};
use crate::runtime_ui::log::LogBuf;

/// Wakes the view (bounded(1): a pending wake-up is enough).
pub type Done = async_channel::Sender<()>;

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        ::log::warn!("readable: could not start {name}: {e}");
    }
}

/// See the module docs. Dropping it ends the thread.
pub struct LogFeed {
    kick: mpsc::SyncSender<()>,
}

impl LogFeed {
    /// Feeds `model` from `buf`'s settled lines, from the first one kept.
    pub fn start(buf: Arc<Mutex<LogBuf>>, model: Shared, done: Done) -> LogFeed {
        let (kick, rx) = mpsc::sync_channel::<()>(1);
        spawn("iridis-readable-log", move || {
            let mut next: u64 = 0;
            let mut lines: Vec<String> = Vec::with_capacity(BATCH);
            while rx.recv().is_ok() {
                loop {
                    lines.clear();
                    {
                        let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
                        let dropped = b.dropped_lines();
                        // A redraw rewrote lines already taken: take their final text
                        // again once they settle (ADR 1161).
                        if let Some(r) = b.take_rewritten() {
                            next = next.min(r);
                        }
                        // Only settled lines: those a redraw can still reach wait in the
                        // view's tail.
                        let end = dropped + b.settled() as u64;
                        // Lines the console's cap dropped before we read them are gone.
                        next = next.max(dropped);
                        let upto = end.min(next + BATCH as u64);
                        for abs in next..upto {
                            lines.push(b.line((abs - dropped) as usize).to_owned());
                        }
                        next = upto;
                    }
                    if lines.is_empty() {
                        break;
                    }
                    let mut m = lock(&model);
                    for l in &lines {
                        m.out.push_line(l);
                    }
                    m.relayout();
                    drop(m);
                    let _ = done.try_send(());
                }
            }
        });
        LogFeed { kick }
    }

    /// New output arrived.
    pub fn kick(&self) {
        let _ = self.kick.try_send(());
    }
}

enum Msg {
    Bytes(Vec<u8>),
    Finish,
}

/// See the module docs. Dropping it ends the thread (after what was sent).
pub struct BytesFeed {
    tx: mpsc::Sender<Msg>,
}

impl BytesFeed {
    /// Feeds `model` with what is sent.
    pub fn start(model: Shared, done: Done) -> BytesFeed {
        let (tx, rx) = mpsc::channel::<Msg>();
        spawn("iridis-readable-bytes", move || {
            let mut split = Splitter::new();
            while let Ok(first) = rx.recv() {
                let mut m = lock(&model);
                let mut pushed = 0usize;
                let mut msg = Some(first);
                while let Some(x) = msg.take() {
                    match x {
                        Msg::Bytes(b) => split.push(&b, |l| {
                            m.out.push_line(l);
                            pushed += 1;
                        }),
                        Msg::Finish => {
                            if let Some(l) = split.finish() {
                                m.out.push_line(&l);
                            }
                            m.out.finish();
                        }
                    }
                    if pushed < BATCH {
                        msg = rx.try_recv().ok();
                    }
                }
                m.relayout();
                drop(m);
                let _ = done.try_send(());
            }
        });
        BytesFeed { tx }
    }

    /// Program output (any chunking; ANSI escapes are dropped).
    pub fn push(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(Msg::Bytes(bytes));
    }

    /// One line of text (a line break is added).
    pub fn push_line(&self, line: &str) {
        let mut b = Vec::with_capacity(line.len() + 1);
        b.extend_from_slice(line.as_bytes());
        b.push(b'\n');
        self.push(b);
    }

    /// The output ended.
    pub fn finish(&self) {
        let _ = self.tx.send(Msg::Finish);
    }
}

/// Records asked for per LOG_READ.
const PAGE: u32 = 512;
/// How long one LOG_READ waits for a record.
const WAIT: Duration = Duration::from_secs(2);

/// See the module docs. Dropping it stops polling (within one [`WAIT`]).
pub struct HandlerFeed {
    stop: Arc<AtomicBool>,
}

impl HandlerFeed {
    /// Installs the handler and feeds its records. Without the capability (an older
    /// helper), or when it cannot be installed, the text recogniser alone gives the
    /// entries.
    pub fn start(client: RuntimeClient, model: Shared, done: Done) -> HandlerFeed {
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        spawn("iridis-readable-handler", move || {
            let installed = client.log_start().and_then(|p| p.wait()).unwrap_or(false);
            if !installed {
                ::log::info!("readable: the Logger handler is not available; text only");
                return;
            }
            let mut after = 0u64;
            let mut dropped = 0u64;
            while !st.load(Ordering::Relaxed) {
                let page = match client.log_read(after, PAGE, WAIT).and_then(|p| p.wait()) {
                    Ok(p) => p,
                    // The session ended.
                    Err(_) => return,
                };
                after = page.next.max(after);
                if page.dropped > dropped {
                    ::log::info!(
                        "readable: the helper dropped {} log records",
                        page.dropped - dropped
                    );
                    dropped = page.dropped;
                }
                if !page.records.is_empty() {
                    let mut m = lock(&model);
                    for r in page.records {
                        m.out.push_record(Record::from_log(r));
                    }
                    m.relayout();
                    drop(m);
                    let _ = done.try_send(());
                }
                if !page.running {
                    return;
                }
            }
            if let Ok(p) = client.log_stop() {
                let _ = p.wait();
            }
        });
        HandlerFeed { stop }
    }
}

impl Drop for HandlerFeed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readable::model::Readable;
    use ide_output::frames::Classifier;

    fn wait_for(rx: &async_channel::Receiver<()>, model: &Shared, f: impl Fn(&Shared) -> bool) {
        for _ in 0..200 {
            if f(model) {
                return;
            }
            let _ = rx.recv_blocking();
        }
        panic!("the feed did not deliver");
    }

    #[test]
    fn the_log_feed_takes_complete_lines_only() {
        let buf = Arc::new(Mutex::new(LogBuf::new()));
        let model = Readable::shared(Classifier::with_apps(&["shop"]));
        let (tx, rx) = async_channel::bounded(1);
        let feed = LogFeed::start(buf.clone(), model.clone(), tx);
        buf.lock()
            .unwrap()
            .push(b"12:00:00.000 [info] one\n12:00:00.001 [info] tw");
        feed.kick();
        wait_for(&rx, &model, |m| lock(m).out.end_line() == 1);
        buf.lock().unwrap().push(b"o\n");
        feed.kick();
        wait_for(&rx, &model, |m| lock(m).out.end_line() == 2);
        assert_eq!(lock(&model).out.line(1), "12:00:00.001 [info] two");
    }

    /// ADR 1161: a multi-line progress display that redraws with cursor-up. On main the
    /// readable view kept whichever frame it had read first ("0%") and never the last one.
    /// Now the frames in between wait in the tail and the final text is taken.
    #[test]
    fn the_log_feed_takes_the_last_frame_of_a_redraw() {
        let buf = Arc::new(Mutex::new(LogBuf::new()));
        let model = Readable::shared(Classifier::with_apps(&["shop"]));
        let (tx, rx) = async_channel::bounded(1);
        let feed = LogFeed::start(buf.clone(), model.clone(), tx);
        buf.lock().unwrap().push(b"Fetching\na 0%\nb 0%\n");
        feed.kick();
        wait_for(&rx, &model, |m| lock(m).out.end_line() == 3);
        for i in 1..=50 {
            buf.lock()
                .unwrap()
                .push(format!("\x1b[2A\x1b[2Ka {i}%\n\x1b[2Kb {i}%\n").as_bytes());
            feed.kick();
        }
        buf.lock().unwrap().push(b"done\n");
        buf.lock().unwrap().settle();
        feed.kick();
        wait_for(&rx, &model, |m| lock(m).out.end_line() == 6);
        let m = lock(&model);
        let lines: Vec<&str> = (0..m.out.end_line()).map(|i| m.out.line(i)).collect();
        // The first frame was taken before any redraw; then the final one, then the rest.
        assert_eq!(
            lines,
            ["Fetching", "a 0%", "b 0%", "a 50%", "b 50%", "done"]
        );
    }

    #[test]
    fn the_bytes_feed_splits_and_finishes() {
        let model = Readable::shared(Classifier::with_apps(&["shop"]));
        let (tx, rx) = async_channel::bounded(1);
        let feed = BytesFeed::start(model.clone(), tx);
        feed.push(b"\x1b[31m** (RuntimeError) bo".to_vec());
        feed.push(b"om\x1b[0m\n    lib/shop.ex:1: Shop.f/0".to_vec());
        feed.finish();
        wait_for(&rx, &model, |m| lock(m).out.end_line() == 2);
        let m = lock(&model);
        assert_eq!(m.out.line(0), "** (RuntimeError) boom");
        assert!(m.last_error().is_some());
    }
}
