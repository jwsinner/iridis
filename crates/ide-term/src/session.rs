//! A terminal session: an [`Emu`] fed from a PTY on a reader thread, keystrokes written
//! by a writer thread (ADR 0410).
//!
//! The reader parses output under the session's lock in slices of at most
//! [`FEED_SLICE`] bytes, so the UI thread, which takes the same lock to copy the screen,
//! never waits for more than one slice (about 0.1 ms; see `docs/perf/c-06-terminal.md`).
//! Replies the program asked for (cursor position, device attributes) go straight to the
//! writer. After each chunk the reader calls `wake`, which the UI turns into at most one
//! redraw per frame. Nothing runs while the program is quiet.
//!
//! The lock is alacritty_terminal's `FairMutex`: the reader and the UI take turns, so a
//! program writing as fast as it can (`cat` of a large file) cannot starve the frame.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use alacritty_terminal::sync::FairMutex;

use crate::emu::Emu;

/// The most bytes parsed per lock (see the module docs).
pub const FEED_SLICE: usize = 16 << 10;

/// Called on the reader thread after output was parsed (and once at the end).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Called on the reader thread with each raw chunk before it is parsed (the IEx console
/// feeds the runtime helper's diagnostics from it).
pub type Tap = Box<dyn FnMut(&[u8]) + Send>;

/// The screen shared between the reader thread and the UI.
pub type SharedEmu = Arc<FairMutex<Emu>>;

/// See the module docs.
pub struct Session {
    emu: SharedEmu,
    input: mpsc::Sender<Vec<u8>>,
    ended: Arc<AtomicBool>,
}

impl Session {
    /// Starts the reader (and, with `writer`, the writer) thread for a PTY's two ends.
    pub fn start(
        reader: impl Read + Send + 'static,
        writer: Option<Box<dyn Write + Send>>,
        emu: Emu,
        wake: Wake,
        tap: Option<Tap>,
    ) -> Session {
        let emu = Arc::new(FairMutex::new(emu));
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        if let Some(mut w) = writer {
            let _ = std::thread::Builder::new()
                .name("iridis-term-write".into())
                .spawn(move || {
                    while let Ok(b) = rx.recv() {
                        if w.write_all(&b).and_then(|_| w.flush()).is_err() {
                            break;
                        }
                    }
                });
        }
        let ended = Arc::new(AtomicBool::new(false));
        let (e, end, reply) = (emu.clone(), ended.clone(), tx.clone());
        let _ = std::thread::Builder::new()
            .name("iridis-term-read".into())
            .spawn(move || read_loop(reader, &e, &reply, &wake, tap, &end));
        Session {
            emu,
            input: tx,
            ended,
        }
    }

    /// The screen (lock it briefly: the reader parses under the same lock).
    pub fn emu(&self) -> &SharedEmu {
        &self.emu
    }

    /// Queues `bytes` for the program (keystrokes, pastes, mouse reports).
    pub fn send(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.input.send(bytes);
        }
    }

    /// True once the PTY reached end of file (the program and everything holding the
    /// terminal exited).
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }
}

fn read_loop(
    mut reader: impl Read,
    emu: &FairMutex<Emu>,
    reply: &mpsc::Sender<Vec<u8>>,
    wake: &Wake,
    mut tap: Option<Tap>,
    ended: &AtomicBool,
) {
    let mut buf = vec![0u8; 64 << 10];
    let mut replies = Vec::new();
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if let Some(t) = tap.as_mut() {
            t(&buf[..n]);
        }
        for slice in buf[..n].chunks(FEED_SLICE) {
            let mut e = emu.lock();
            e.feed(slice);
            e.take_replies(&mut replies);
        }
        if !replies.is_empty() {
            let _ = reply.send(std::mem::take(&mut replies));
        }
        wake();
    }
    ended.store(true, Ordering::Release);
    wake();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::{Frame, Size};
    use std::sync::atomic::AtomicUsize;

    /// A writer the test can read back.
    #[derive(Clone)]
    struct Sink(Arc<FairMutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn output_is_parsed_and_replies_written_back() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let sink = Sink(Arc::new(FairMutex::new(Vec::new())));
        let tapped = Arc::new(AtomicUsize::new(0));
        let t = tapped.clone();
        let s = Session::start(
            &b"hello\r\n\x1b[6n"[..],
            Some(Box::new(sink.clone())),
            Emu::new(Size::new(4, 20), 100),
            Arc::new(move || {
                w.fetch_add(1, Ordering::Relaxed);
            }),
            Some(Box::new(move |c: &[u8]| {
                t.fetch_add(c.len(), Ordering::Relaxed);
            })),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !(s.ended() && !sink.0.lock().is_empty()) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(s.ended());
        assert_eq!(&*sink.0.lock(), b"\x1b[2;1R");
        assert_eq!(tapped.load(Ordering::Relaxed), 11);
        assert!(
            wakes.load(Ordering::Relaxed) >= 2,
            "after output and at the end"
        );
        let mut f = Frame::default();
        s.emu().lock().snapshot(&mut f);
        assert_eq!(f.rows[0].text, "hello");
    }
}
