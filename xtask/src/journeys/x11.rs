//! The window's close button under X11, for journeys (ADR 1250): what a window manager
//! sends when the user clicks ×, a `WM_DELETE_WINDOW` client message, sent to the app's
//! top-level windows (found by `_NET_WM_PID`). Xvfb has no window manager and gpui-kit's
//! driver has no close command, so the harness speaks the X protocol itself: a handful of
//! requests over the display's Unix socket, no new crate. The harness's own Xvfb takes
//! local connections without authorisation.

use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;

use crate::util::Res;

/// Asks the top-level windows of process `pid` on `display` (`:N`) to close, as the
/// window's × does. Returns how many windows were asked.
pub fn close_windows_of(display: &str, pid: u32) -> Res<usize> {
    let n = display
        .trim_start_matches(':')
        .split('.')
        .next()
        .unwrap_or("")
        .to_owned();
    let path = format!("/tmp/.X11-unix/X{n}");
    let mut x = Conn {
        s: UnixStream::connect(&path).map_err(|e| format!("X display {display}: {e}"))?,
    };
    let root = x.setup()?;
    let protocols = x.intern("WM_PROTOCOLS")?;
    let delete = x.intern("WM_DELETE_WINDOW")?;
    let wm_pid = x.intern("_NET_WM_PID")?;
    let mut asked = 0;
    for w in x.children(root)? {
        if x.cardinal(w, wm_pid)? != Some(pid) {
            continue;
        }
        x.client_message(w, protocols, delete)?;
        asked += 1;
    }
    // A round trip: the server has handled the messages before this returns.
    x.intern("WM_PROTOCOLS")?;
    if asked == 0 {
        return Err(format!("no top-level window of pid {pid} on {display}"));
    }
    Ok(asked)
}

struct Conn {
    s: UnixStream,
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn pad4(n: usize) -> usize {
    (n + 3) & !3
}

impl Conn {
    fn send(&mut self, req: &[u8]) -> Res<()> {
        self.s.write_all(req).map_err(|e| format!("X request: {e}"))
    }

    fn read(&mut self, n: usize) -> Res<Vec<u8>> {
        let mut b = vec![0u8; n];
        self.s
            .read_exact(&mut b)
            .map_err(|e| format!("X reply: {e}"))?;
        Ok(b)
    }

    /// The connection setup (little-endian, no authorisation); returns the first
    /// screen's root window.
    fn setup(&mut self) -> Res<u32> {
        self.send(&[b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0])?;
        let head = self.read(8)?;
        let extra = usize::from(u16_at(&head, 6)) * 4;
        let body = self.read(extra)?;
        if head[0] != 1 {
            let why =
                String::from_utf8_lossy(&body[..usize::from(head[1]).min(body.len())]).into_owned();
            return Err(format!("the X server refused the connection: {why}"));
        }
        root_window(&body)
    }

    /// One reply (events and errors skipped and reported).
    fn reply(&mut self) -> Res<Vec<u8>> {
        loop {
            let head = self.read(32)?;
            match head[0] {
                0 => return Err(format!("X error {} (major opcode {})", head[1], head[10])),
                1 => {
                    let extra = u32_at(&head, 4) as usize * 4;
                    let mut all = head;
                    all.extend(self.read(extra)?);
                    return Ok(all);
                }
                _ => continue, // an event
            }
        }
    }

    fn intern(&mut self, name: &str) -> Res<u32> {
        let req = intern_request(name);
        self.send(&req)?;
        Ok(u32_at(&self.reply()?, 8))
    }

    fn children(&mut self, w: u32) -> Res<Vec<u32>> {
        let mut req = vec![15, 0, 2, 0];
        req.extend(w.to_le_bytes());
        self.send(&req)?;
        let r = self.reply()?;
        let n = usize::from(u16_at(&r, 16));
        Ok((0..n).map(|i| u32_at(&r, 32 + 4 * i)).collect())
    }

    /// A 32-bit property's first value (`_NET_WM_PID`), if the window has it.
    fn cardinal(&mut self, w: u32, prop: u32) -> Res<Option<u32>> {
        let mut req = vec![20, 0, 6, 0];
        for v in [w, prop, 0, 0, 1] {
            req.extend(v.to_le_bytes());
        }
        self.send(&req)?;
        let r = self.reply()?;
        let (format, len) = (r[1], u32_at(&r, 16));
        Ok((format == 32 && len >= 1 && r.len() >= 36).then(|| u32_at(&r, 32)))
    }

    /// SendEvent of a `ClientMessage` (`type`, `data[0]`) to `w`'s owner (empty mask).
    fn client_message(&mut self, w: u32, kind: u32, data0: u32) -> Res<()> {
        let mut req = vec![25, 0, 11, 0];
        req.extend(w.to_le_bytes());
        req.extend(0u32.to_le_bytes());
        let mut ev = vec![33, 32, 0, 0];
        ev.extend(w.to_le_bytes());
        ev.extend(kind.to_le_bytes());
        ev.extend(data0.to_le_bytes());
        ev.resize(32, 0);
        req.extend(ev);
        self.send(&req)
    }
}

/// The first screen's root window in a successful setup reply's body (after its 8-byte
/// head).
fn root_window(body: &[u8]) -> Res<u32> {
    if body.len() < 32 {
        return Err("short X setup reply".into());
    }
    let vendor = usize::from(u16_at(body, 16));
    let formats = usize::from(body[21]);
    let screen = 32 + pad4(vendor) + 8 * formats;
    if body.len() < screen + 4 {
        return Err("short X setup reply".into());
    }
    Ok(u32_at(body, screen))
}

/// `InternAtom` for `name` (only-if-exists off), padded to 4 bytes.
fn intern_request(name: &str) -> Vec<u8> {
    let n = name.len();
    let mut req = vec![16, 0];
    req.extend(((2 + pad4(n) / 4) as u16).to_le_bytes());
    req.extend((n as u16).to_le_bytes());
    req.extend([0, 0]);
    req.extend(name.as_bytes());
    req.resize(8 + pad4(n), 0);
    req
}

#[cfg(test)]
mod tests {
    use super::{intern_request, root_window};

    #[test]
    fn the_root_window_follows_the_vendor_and_formats() {
        // Vendor "Xvfb" (4 bytes), two pixmap formats, then the screen: root 0x1e5.
        let mut body = vec![0u8; 32];
        body[16] = 4;
        body[21] = 2;
        body.extend(b"Xvfb");
        body.extend([0u8; 16]);
        body.extend(0x1e5u32.to_le_bytes());
        assert_eq!(root_window(&body), Ok(0x1e5));
        assert!(root_window(&body[..40]).is_err());
    }

    #[test]
    fn intern_atom_requests_are_padded_and_sized_in_words() {
        let r = intern_request("WM_PROTOCOLS");
        assert_eq!(r.len(), 20);
        assert_eq!(u16::from_le_bytes([r[2], r[3]]), 5);
        assert_eq!(u16::from_le_bytes([r[4], r[5]]), 12);
        let r = intern_request("WM_DELETE_WINDOW");
        assert_eq!((r.len(), r[2]), (24, 6));
    }
}
