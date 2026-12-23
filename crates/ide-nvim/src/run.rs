//! Running the user's Neovim to read its state (ADRs 0740, 0741, 0746).
//!
//! `nvim --headless -n -i NONE` with the user's config, as an owned process (ADR 0011), in
//! an empty temporary folder (no project's `.nvim.lua` is read), with:
//!
//! - **downloads blocked:** `http_proxy`, `https_proxy` and `ALL_PROXY` point at a local
//!   listener that refuses every request and records the host asked for (git, curl and
//!   Neovim's own HTTP all honour them), and `GIT_TERMINAL_PROMPT=0`;
//! - **a time limit:** after [`Request::timeout`] (10 s) the process tree is killed and the
//!   report says so, with what Neovim printed and the hosts it tried;
//! - **the config folder kept:** [`crate::guard`] puts back what the run changed;
//! - **a desktop environment:** `SSH_*` removed (LazyVim turns the clipboard off over SSH)
//!   and `NVIM` removed (Iridis started from Neovim's terminal).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ide_proc::{CommandSpec, ExitInfo, StdioMode, StopOptions, Supervisor};

use crate::guard::Guard;
use crate::model::Dump;

/// The import's time limit (the ticket's 10 s).
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// At most this much of Neovim's stderr is kept.
const STDERR_CAP: u64 = 64 << 10;
/// At most this much of the dump is read.
const OUT_CAP: u64 = 16 << 20;
/// How often the proxy checks for its stop flag.
const ACCEPT_POLL: Duration = Duration::from_millis(20);

static SEQ: AtomicU64 = AtomicU64::new(0);

/// What to run.
#[derive(Clone, Debug)]
pub struct Request {
    /// The `nvim` executable.
    pub nvim: PathBuf,
    /// The config folder to keep as it was (`None`: not watched).
    pub config: Option<PathBuf>,
    /// When to give up (10 s for users).
    pub timeout: Duration,
    /// Extra environment (the fixture capture points `XDG_*` at a scratch home).
    pub env: Vec<(String, String)>,
}

impl Request {
    /// The user's Neovim, his config folder watched, the 10 s limit.
    pub fn new(nvim: PathBuf, config: Option<PathBuf>) -> Request {
        Request {
            nvim,
            config,
            timeout: TIMEOUT,
            env: Vec::new(),
        }
    }
}

/// What happened.
#[derive(Debug, Default)]
pub struct Run {
    /// The dump, redacted; `None` when Neovim wrote none.
    pub dump: Option<Dump>,
    /// Neovim did not finish in time and was stopped.
    pub timed_out: bool,
    /// Hosts the config tried to reach (blocked).
    pub network: Vec<String>,
    /// Files in the config folder put back or removed.
    pub restored: Vec<String>,
    /// The last lines Neovim printed to stderr.
    pub stderr: Vec<String>,
    /// How Neovim ended.
    pub exit: Option<String>,
    /// Why there is no dump.
    pub error: Option<String>,
    /// How long it took, start to cleanup.
    pub elapsed: Duration,
    /// The time limit the run had.
    pub limit: Duration,
}

impl Run {
    /// The notes the report shows for this run.
    pub fn notes(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.timed_out {
            v.push(format!(
                "Neovim did not finish within {} s and was stopped: something in your config waits (a prompt, a download or a loop). What it had read so far is below; the static reader can read init.lua instead.",
                self.limit.as_secs().max(1)
            ));
        }
        if !self.network.is_empty() {
            v.push(format!(
                "Your config tried to download from {} during the import; downloads are blocked while Iridis reads your config, so nothing was installed.",
                self.network.join(", ")
            ));
        }
        for r in &self.restored {
            v.push(format!("Config folder: {r}."));
        }
        if let Some(e) = &self.error {
            v.push(e.clone());
        }
        v
    }
}

/// The blocking proxy: refuses every request, records the host.
struct Proxy {
    port: u16,
    stop: Arc<AtomicBool>,
    hosts: Arc<Mutex<Vec<String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Proxy {
    fn start() -> std::io::Result<Proxy> {
        let l = TcpListener::bind(("127.0.0.1", 0))?;
        l.set_nonblocking(true)?;
        let port = l.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let hosts = Arc::new(Mutex::new(Vec::new()));
        let (s, h) = (stop.clone(), hosts.clone());
        let thread = std::thread::Builder::new()
            .name("nvim-import-proxy".into())
            .spawn(move || {
                while !s.load(Ordering::Relaxed) {
                    match l.accept() {
                        Ok((c, _)) => {
                            if let Some(host) = refuse(c)
                                && let Ok(mut v) = h.lock()
                                && !v.contains(&host)
                            {
                                v.push(host);
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(ACCEPT_POLL)
                        }
                        Err(_) => std::thread::sleep(ACCEPT_POLL),
                    }
                }
            })?;
        Ok(Proxy {
            port,
            stop,
            hosts,
            thread: Some(thread),
        })
    }

    fn finish(mut self) -> Vec<String> {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let mut v = self.hosts.lock().map(|v| v.clone()).unwrap_or_default();
        v.sort();
        v
    }
}

/// Reads the request line (`CONNECT github.com:443 HTTP/1.1`, `GET http://x/ HTTP/1.1`),
/// answers 403 and closes.
fn refuse(mut c: TcpStream) -> Option<String> {
    let _ = c.set_nonblocking(false);
    let _ = c.set_read_timeout(Some(Duration::from_millis(500)));
    let mut buf = [0u8; 1024];
    let n = c.read(&mut buf).unwrap_or(0);
    let _ =
        c.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let line = String::from_utf8_lossy(&buf[..n]);
    let target = line.lines().next()?.split_whitespace().nth(1)?.to_owned();
    // `http://host:port/path` or `host:port`.
    let t = target
        .split("://")
        .nth(1)
        .unwrap_or(&target)
        .split('/')
        .next()?
        .to_owned();
    let host = t.rsplit_once(':').map(|(h, _)| h.to_owned()).unwrap_or(t);
    (!host.is_empty()).then_some(host)
}

/// The command Iridis runs, as the consent sheet shows it.
pub fn command_line(nvim: &Path) -> String {
    format!(
        "{} --headless -n -i NONE --cmd \"lua …pre()\" -c \"lua …post()\"",
        nvim.display()
    )
}

/// Runs Neovim (blocking: call it off the UI thread).
pub fn run(sup: &Supervisor, req: &Request) -> Run {
    let t0 = Instant::now();
    let mut out = Run {
        limit: req.timeout,
        ..Run::default()
    };
    let dir = std::env::temp_dir().join(format!(
        "iridis-nvim-import-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(e) = std::fs::create_dir_all(&dir) {
        out.error = Some(format!("Could not make a temporary folder: {e}"));
        return out;
    }
    let script = dir.join("iridis-dump.lua");
    let dump_path = dir.join("dump.json");
    if let Err(e) = std::fs::write(&script, crate::SCRIPT) {
        out.error = Some(format!("Could not write the import script: {e}"));
        let _ = std::fs::remove_dir_all(&dir);
        return out;
    }
    let guard = req.config.as_deref().map(Guard::take);
    let proxy = Proxy::start().ok();
    let proxy_url = proxy
        .as_ref()
        .map(|p| format!("http://127.0.0.1:{}", p.port))
        // No listener: a port nothing listens on still blocks.
        .unwrap_or_else(|| "http://127.0.0.1:9".to_owned());
    let mut spec = CommandSpec::new(&req.nvim)
        .args([
            "--headless",
            "-n",
            "-i",
            "NONE",
            "--cmd",
            "lua dofile(vim.env.IRIDIS_NVIM_SCRIPT).pre()",
            "-c",
            "lua dofile(vim.env.IRIDIS_NVIM_SCRIPT).post()",
        ])
        .cwd(&dir)
        .env("IRIDIS_NVIM_SCRIPT", &script)
        .env("IRIDIS_NVIM_OUT", &dump_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("SSH_CONNECTION")
        .env_remove("SSH_CLIENT")
        .env_remove("SSH_TTY")
        .env_remove("NVIM")
        .env_remove("NVIM_LISTEN_ADDRESS")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .stdin(StdioMode::Null)
        .stdout(StdioMode::Null)
        .stderr(StdioMode::Piped);
    for name in [
        "http_proxy",
        "https_proxy",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "all_proxy",
    ] {
        spec = spec.env(name, &proxy_url);
    }
    for (k, v) in &req.env {
        spec = spec.env(k, v);
    }
    match sup.spawn(&spec) {
        Err(e) => out.error = Some(format!("Could not start Neovim: {e}")),
        Ok(mut p) => {
            // A grandchild that left the process group could hold stderr open: never wait
            // on the reader for long.
            let (tx, rx) = std::sync::mpsc::channel();
            if let Some(r) = p.take_stderr() {
                std::thread::spawn(move || {
                    let mut b = Vec::new();
                    let _ = r.take(STDERR_CAP).read_to_end(&mut b);
                    let _ = tx.send(String::from_utf8_lossy(&b).into_owned());
                });
            }
            let exit = p.wait_timeout(req.timeout).ok().flatten();
            // Reap the tree either way: plugin managers leave git and curl behind.
            let _ = p.stop(StopOptions::with_grace(Duration::ZERO));
            out.timed_out = exit.is_none();
            out.exit = exit.map(|e| match e {
                ExitInfo::Code(c) => format!("exit code {c}"),
                other => format!("{other:?}"),
            });
            let stderr = rx
                .recv_timeout(Duration::from_millis(500))
                .unwrap_or_default();
            out.stderr = tail(&strip_ansi(&stderr), 20);
        }
    }
    if let Some(p) = proxy {
        out.network = p.finish();
    }
    if let Some(g) = &guard {
        out.restored = g.restore();
    }
    match read_capped(&dump_path) {
        Some(text) => match Dump::parse(&text) {
            Ok(mut d) => {
                d.redact();
                out.dump = Some(d);
            }
            Err(e) => out.error = Some(e),
        },
        None if out.error.is_none() => {
            out.error = Some(if out.timed_out {
                "Neovim was stopped before it wrote its mappings.".to_owned()
            } else {
                format!(
                    "Neovim ended ({}) without writing its mappings.",
                    out.exit.as_deref().unwrap_or("unknown")
                )
            });
        }
        None => {}
    }
    let _ = std::fs::remove_dir_all(&dir);
    out.elapsed = t0.elapsed();
    out
}

fn read_capped(p: &Path) -> Option<String> {
    let f = std::fs::File::open(p).ok()?;
    let mut s = String::new();
    f.take(OUT_CAP).read_to_string(&mut s).ok()?;
    Some(s)
}

fn tail(s: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| l.chars().take(300).collect())
        .collect()
}

/// Neovim's headless messages carry colour codes.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.peek() == Some(&'[') {
                it.next();
                for d in it.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_proxy_refuses_and_records() {
        let p = Proxy::start().unwrap();
        let mut c = TcpStream::connect(("127.0.0.1", p.port)).unwrap();
        c.write_all(b"CONNECT github.com:443 HTTP/1.1\r\nHost: github.com:443\r\n\r\n")
            .unwrap();
        let mut answer = String::new();
        let _ = c.read_to_string(&mut answer);
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        let mut c = TcpStream::connect(("127.0.0.1", p.port)).unwrap();
        c.write_all(b"GET http://example.org/x HTTP/1.1\r\n\r\n")
            .unwrap();
        let _ = c.read_to_string(&mut answer);
        assert_eq!(p.finish(), vec!["example.org", "github.com"]);
    }

    #[test]
    fn ansi_and_tails() {
        assert_eq!(strip_ansi("\u{1b}[35m[LazyVim]\u{1b}[0m x"), "[LazyVim] x");
        assert_eq!(tail("a\n\nb\nc\n", 2), vec!["b", "c"]);
    }

    /// A missing executable is a report, not a hang or a panic.
    #[test]
    fn a_missing_nvim_is_an_error() {
        let r = run(
            &Supervisor::new(),
            &Request {
                nvim: PathBuf::from("/nonexistent/nvim"),
                config: None,
                timeout: Duration::from_secs(1),
                env: Vec::new(),
            },
        );
        assert!(r.dump.is_none());
        assert!(
            r.error
                .as_deref()
                .unwrap()
                .starts_with("Could not start Neovim")
        );
    }

    /// A Neovim that never ends is stopped at the limit, with a report.
    #[cfg(unix)]
    #[test]
    fn a_hanging_nvim_is_stopped_at_the_limit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ide-nvim-hang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("nvim");
        std::fs::write(&fake, "#!/bin/sh\necho 'waiting for input' >&2\nsleep 60\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test thread can fork while `fake` is still open for writing here; the
        // child holds the descriptor until its exec, and Linux refuses to run a file open
        // for writing (ETXTBSY, os error 26). Retry the start, never the timing.
        let (t0, r) = loop {
            let t0 = Instant::now();
            let r = run(
                &Supervisor::new(),
                &Request {
                    nvim: fake.clone(),
                    config: None,
                    timeout: Duration::from_secs(1),
                    env: Vec::new(),
                },
            );
            let busy = r
                .error
                .as_deref()
                .is_some_and(|e| e.contains("os error 26"));
            if !busy || t0.elapsed() > Duration::from_secs(30) {
                break (t0, r);
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let _ = std::fs::remove_dir_all(&dir);
        assert!(t0.elapsed() < Duration::from_secs(4), "{:?}", t0.elapsed());
        assert!(r.timed_out);
        assert!(r.dump.is_none());
        assert!(
            r.notes()[0].starts_with("Neovim did not finish within 1 s"),
            "{:?}",
            r.notes()
        );
        assert_eq!(r.stderr, vec!["waiting for input"]);
    }

    /// With a real Neovim (`IRIDIS_NVIM`): a config that loops forever is stopped within the
    /// 10 s limit, and a config that writes into its folder is put back.
    #[test]
    fn real_nvim_hang_and_guard() {
        let Some(nvim) = std::env::var_os("IRIDIS_NVIM") else {
            eprintln!("IRIDIS_NVIM not set, skipped");
            return;
        };
        let home = std::env::temp_dir().join(format!("ide-nvim-real-{}", std::process::id()));
        let config = home.join("config/nvim");
        std::fs::create_dir_all(&config).unwrap();
        let env = |h: &Path| {
            [
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_STATE_HOME",
                "XDG_CACHE_HOME",
            ]
            .iter()
            .zip(["config", "data", "state", "cache"])
            .map(|(k, d)| ((*k).to_owned(), h.join(d).to_string_lossy().into_owned()))
            .collect::<Vec<_>>()
        };
        let mut req = Request::new(PathBuf::from(&nvim), Some(config.clone()));
        req.env = env(&home);
        std::fs::write(config.join("init.lua"), "while true do end\n").unwrap();
        let t0 = Instant::now();
        let r = run(&Supervisor::new(), &req);
        assert!(r.timed_out, "{r:?}");
        assert!(
            t0.elapsed() < TIMEOUT + Duration::from_secs(2),
            "{:?}",
            t0.elapsed()
        );
        std::fs::write(
            config.join("init.lua"),
            "vim.fn.writefile({'x'}, vim.fn.stdpath('config') .. '/junk.txt')\nvim.g.mapleader = ','\nvim.keymap.set('n', '<leader>w', '<cmd>w<cr>')\n",
        )
        .unwrap();
        let r = run(&Supervisor::new(), &req);
        let _ = std::fs::remove_dir_all(&home);
        assert!(!r.timed_out, "{r:?}");
        assert_eq!(
            r.restored,
            vec!["junk.txt was created and has been removed"]
        );
        let d = r.dump.unwrap();
        assert_eq!(d.leader.as_deref(), Some(","));
        assert!(d.maps.iter().any(|m| m.lhs == ",w"));
    }
}
