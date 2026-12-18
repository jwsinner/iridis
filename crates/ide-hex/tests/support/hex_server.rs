//! A static HTTP/1.1 file server on 127.0.0.1 for the local Hex repository the fetch tests
//! build (`fake_hex.exs`). Requests whose path starts with a stall prefix block until
//! released, so a test can cancel a fetch, or edit files, while Mix is mid-download.
//! std only; `Connection: close` on every response.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct State {
    /// Paths requested, in order.
    log: Vec<String>,
    /// Requests whose path starts with one of these wait.
    stall: Vec<String>,
    /// Requests waiting now.
    stalled: Vec<String>,
    closed: bool,
}

pub struct HexServer {
    pub url: String,
    state: Arc<(Mutex<State>, Condvar)>,
}

impl HexServer {
    /// Serves `root` (the repository's `public` directory, which may still be empty).
    pub fn start(root: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let (st, root) = (state.clone(), root.to_owned());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                if st.0.lock().unwrap().closed {
                    return;
                }
                let (st, root) = (st.clone(), root.clone());
                std::thread::spawn(move || serve(conn, &root, &st));
            }
        });
        Self { url, state }
    }

    /// Makes requests under `prefix` wait until [`release`](Self::release).
    pub fn stall(&self, prefix: &str) {
        self.state.0.lock().unwrap().stall.push(prefix.to_owned());
    }

    /// Lets every stalled request through.
    pub fn release(&self) {
        let (m, cv) = &*self.state;
        m.lock().unwrap().stall.clear();
        cv.notify_all();
    }

    /// Paths requested so far.
    pub fn log(&self) -> Vec<String> {
        self.state.0.lock().unwrap().log.clone()
    }

    /// Waits until a request under `prefix` is stalled; false after `timeout`.
    pub fn wait_stalled(&self, prefix: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (m, cv) = &*self.state;
        let mut s = m.lock().unwrap();
        loop {
            if s.stalled.iter().any(|p| p.starts_with(prefix)) {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            s = cv.wait_timeout(s, left).unwrap().0;
        }
    }
}

impl Drop for HexServer {
    fn drop(&mut self) {
        let (m, cv) = &*self.state;
        {
            let mut s = m.lock().unwrap();
            s.closed = true;
            s.stall.clear();
        }
        cv.notify_all();
        // Wake the accept loop so it sees `closed`.
        let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
    }
}

fn serve(conn: TcpStream, root: &Path, st: &(Mutex<State>, Condvar)) {
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    // Headers: read and ignore.
    loop {
        let mut h = String::new();
        match reader.read_line(&mut h) {
            Ok(0) | Err(_) => break,
            Ok(_) if h == "\r\n" || h == "\n" => break,
            Ok(_) => {}
        }
    }
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let path = path.split('?').next().unwrap_or("/").to_owned();
    {
        let (m, cv) = st;
        let mut s = m.lock().unwrap();
        s.log.push(path.clone());
        if s.stall.iter().any(|p| path.starts_with(p.as_str())) {
            s.stalled.push(path.clone());
            cv.notify_all();
            while !s.closed && s.stall.iter().any(|p| path.starts_with(p.as_str())) {
                s = cv.wait(s).unwrap();
            }
            s.stalled.retain(|p| p != &path);
        }
    }
    let file: PathBuf = root.join(path.trim_start_matches('/'));
    let mut out = conn;
    let body = if path.contains("..") {
        None
    } else {
        std::fs::read(&file).ok()
    };
    let _ = match body {
        Some(b) => {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                b.len()
            );
            out.write_all(head.as_bytes())
                .and_then(|_| out.write_all(&b))
        }
        None => out
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    };
    let _ = out.flush();
}
