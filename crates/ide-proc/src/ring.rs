//! Bounded output capture with explicit truncation (spec RE-02).

use std::fmt;
use std::io::{self, Read};

/// A fixed-capacity byte ring that keeps the most recent output of a process.
///
/// Invariants:
/// - The backing buffer is allocated once in [`OutputRing::new`] and never grows; pushing
///   and reading allocate nothing.
/// - `len() <= capacity()`. When a write would exceed the capacity the oldest bytes are
///   discarded and counted in [`OutputRing::dropped`]; nothing is lost silently.
/// - Bytes carry absolute offsets: the byte at offset `o` is the `o`-th byte ever written
///   (`0..total_written()`). Offsets `>= dropped()` are retained, so a consumer that
///   remembers an offset can ask for "everything since" ([`OutputRing::since`]) and learns
///   exactly how much it missed.
#[derive(Debug)]
pub struct OutputRing {
    buf: Box<[u8]>,
    /// Index in `buf` of the oldest retained byte.
    start: usize,
    /// Number of retained bytes.
    len: usize,
    /// Bytes discarded from the front since creation (or the last [`OutputRing::clear`]).
    dropped: u64,
}

/// Marks a gap in captured output: `dropped_bytes` bytes were discarded before the data
/// that follows. Its [`fmt::Display`] form is the visible truncation line shown to users.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Truncation {
    /// Number of bytes that were discarded.
    pub dropped_bytes: u64,
}

impl fmt::Display for Truncation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[... {} bytes of earlier output truncated ...]",
            self.dropped_bytes
        )
    }
}

/// A view of retained output: an optional truncation marker, then the bytes in order
/// (split in two because the ring may wrap).
#[derive(Clone, Copy, Debug)]
pub struct OutputView<'a> {
    /// Present when bytes the caller asked for were already discarded.
    pub truncated: Option<Truncation>,
    /// First (older) part of the retained bytes.
    pub head: &'a [u8],
    /// Second (newer) part; empty unless the ring wrapped.
    pub tail: &'a [u8],
    /// Absolute offset just past the last byte in this view; pass it to
    /// [`OutputRing::since`] next time to get only new output.
    pub end_offset: u64,
}

impl OutputView<'_> {
    /// Total number of bytes in the view (excluding the marker).
    pub fn len(&self) -> usize {
        self.head.len() + self.tail.len()
    }

    /// True when the view holds no bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl OutputRing {
    /// Creates a ring retaining at most `capacity` bytes. A zero capacity is raised to 1.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            buf: vec![0u8; capacity].into_boxed_slice(),
            start: 0,
            len: 0,
            dropped: 0,
        }
    }

    /// Maximum number of retained bytes.
    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    /// Number of retained bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// True when nothing is retained.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Bytes discarded from the front so far.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Bytes ever written (retained plus dropped).
    pub fn total_written(&self) -> u64 {
        self.dropped + self.len as u64
    }

    /// Discards everything, including the dropped-byte count.
    pub fn clear(&mut self) {
        self.start = 0;
        self.len = 0;
        self.dropped = 0;
    }

    /// Appends `bytes`, discarding the oldest bytes if needed. Never allocates.
    pub fn push(&mut self, mut bytes: &[u8]) {
        let cap = self.buf.len();
        if bytes.len() >= cap {
            // Only the last `cap` bytes can survive.
            let skip = bytes.len() - cap;
            self.dropped += (self.len + skip) as u64;
            bytes = &bytes[skip..];
            self.buf.copy_from_slice(bytes);
            self.start = 0;
            self.len = cap;
            return;
        }
        let overflow = (self.len + bytes.len()).saturating_sub(cap);
        if overflow > 0 {
            self.start = (self.start + overflow) % cap;
            self.len -= overflow;
            self.dropped += overflow as u64;
        }
        let write_at = (self.start + self.len) % cap;
        let first = bytes.len().min(cap - write_at);
        self.buf[write_at..write_at + first].copy_from_slice(&bytes[..first]);
        self.buf[..bytes.len() - first].copy_from_slice(&bytes[first..]);
        self.len += bytes.len();
    }

    /// Performs one `read` from `reader` directly into the ring's free space (no
    /// intermediate buffer), discarding the oldest bytes if the ring is full.
    /// Returns the number of bytes read; `Ok(0)` means end of stream.
    pub fn read_from<R: Read + ?Sized>(&mut self, reader: &mut R) -> io::Result<usize> {
        let cap = self.buf.len();
        if self.len == cap {
            // Full: read into the slot holding the oldest data; only the bytes actually
            // read are dropped.
            let chunk = cap - self.start;
            let at = self.start;
            let n = read_retrying(reader, &mut self.buf[at..at + chunk])?;
            // Bytes [at, at+n) were the oldest; they are now the newest.
            self.start = (self.start + n) % cap;
            self.dropped += n as u64;
            return Ok(n);
        }
        let write_at = (self.start + self.len) % cap;
        let contiguous = if write_at >= self.start {
            cap - write_at
        } else {
            self.start - write_at
        };
        let room = contiguous.min(cap - self.len);
        let n = read_retrying(reader, &mut self.buf[write_at..write_at + room])?;
        self.len += n;
        Ok(n)
    }

    /// All retained bytes, with a truncation marker if anything was ever dropped.
    pub fn view(&self) -> OutputView<'_> {
        self.since(0)
    }

    /// Bytes from absolute `offset` onward. If `offset` was already discarded, the view
    /// starts at the oldest retained byte and carries a [`Truncation`] saying how many of
    /// the requested bytes were lost. An offset past the end yields an empty view.
    pub fn since(&self, offset: u64) -> OutputView<'_> {
        let end_offset = self.total_written();
        let truncated = (offset < self.dropped).then(|| Truncation {
            dropped_bytes: self.dropped - offset,
        });
        let from = offset.clamp(self.dropped, end_offset);
        let skip = (from - self.dropped) as usize;
        let cap = self.buf.len();
        let first_len = self.len.min(cap - self.start);
        let (mut head, mut tail) = (
            &self.buf[self.start..self.start + first_len],
            &self.buf[..self.len - first_len],
        );
        if skip >= head.len() {
            tail = &tail[skip - head.len()..];
            head = &[];
        } else {
            head = &head[skip..];
        }
        OutputView {
            truncated,
            head,
            tail,
            end_offset,
        }
    }

    /// Rotates the buffer in place so the retained bytes are contiguous, and returns them.
    /// Allocation-free; O(capacity) when the ring has wrapped.
    pub fn make_contiguous(&mut self) -> &[u8] {
        if self.start + self.len > self.buf.len() {
            self.buf.rotate_left(self.start);
            self.start = 0;
        }
        &self.buf[self.start..self.start + self.len]
    }
}

fn read_retrying<R: Read + ?Sized>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match reader.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(v: OutputView<'_>) -> Vec<u8> {
        let mut out = v.head.to_vec();
        out.extend_from_slice(v.tail);
        out
    }

    #[test]
    fn keeps_latest_bytes_and_counts_dropped() {
        let mut r = OutputRing::new(8);
        r.push(b"abcdef");
        assert_eq!(collect(r.view()), b"abcdef");
        assert!(r.view().truncated.is_none());
        r.push(b"ghij");
        assert_eq!(collect(r.view()), b"cdefghij");
        assert_eq!(r.dropped(), 2);
        assert_eq!(r.view().truncated, Some(Truncation { dropped_bytes: 2 }));
        r.push(b"0123456789AB");
        assert_eq!(collect(r.view()), b"456789AB");
        assert_eq!(r.dropped(), 14);
        assert_eq!(r.total_written(), 22);
    }

    #[test]
    fn since_reports_gap_and_new_bytes() {
        let mut r = OutputRing::new(4);
        r.push(b"ab");
        let v = r.since(0);
        assert_eq!(collect(v), b"ab");
        let mark = v.end_offset;
        r.push(b"cdefg");
        let v = r.since(mark);
        // "cdefg" written at offsets 2..7; ring keeps "defg" (3..7): offset 2 lost.
        assert_eq!(v.truncated, Some(Truncation { dropped_bytes: 1 }));
        assert_eq!(collect(v), b"defg");
        assert!(r.since(v.end_offset).is_empty());
        assert!(r.since(100).is_empty());
        assert_eq!(collect(r.since(5)), b"fg");
    }

    #[test]
    fn read_from_fills_without_growth() {
        let data: Vec<u8> = (0..100u8).collect();
        let mut src: &[u8] = &data;
        let mut r = OutputRing::new(16);
        while r.read_from(&mut src).unwrap() > 0 {}
        assert_eq!(r.len(), 16);
        assert_eq!(r.total_written(), 100);
        assert_eq!(collect(r.view()), &data[84..]);
        assert_eq!(r.make_contiguous(), &data[84..]);
    }

    #[test]
    fn truncation_marker_is_visible() {
        let t = Truncation { dropped_bytes: 42 };
        let mut s = String::new();
        std::fmt::write(&mut s, format_args!("{t}")).unwrap();
        assert!(s.contains("42 bytes"));
    }
}
