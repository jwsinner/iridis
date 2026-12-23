//! Mix's own compile notifications, received by the IDE (ticket C-10; ADR 0470).
//!
//! Since Elixir 1.18 every Mix compile of a project broadcasts `{:modules_compiled, info}`
//! to the other OS processes working on the same build directory (`Mix.Sync.PubSub`): a
//! subscriber listens on a loopback TCP port and leaves an empty file `port_<P>` in
//! `<tmp>/mix_pubsub_user<uid>/<base64url(md5(build path))>/`; a compiling Mix lists that
//! directory, connects to each port and writes
//! `"mixpubsub" <16-byte md5> <u64 size> <term_to_binary(message)>`. `info.os_pid` is the
//! OS process that compiled. A compile inside a running VM (IEx `recompile`, the Phoenix
//! code reloader) has already loaded the new modules into that VM when it broadcasts (Mix's
//! own `IEx.MixListener` and `Phoenix.CodeReloader.MixListener` say so and ignore events of
//! their own OS pid): an event whose `os_pid` is a running app's VM means that app now runs
//! the new code.
//!
//! [`Listener`] subscribes the IDE the same way: one socket, a port file per build-path key
//! (cheap: Mix only lists the directory and connects), a thread blocked in `accept` that
//! decodes each message with the bounded ETF decoder ([`TermTree`]) and hands
//! [`MixEvent`]s to a callback. Nothing runs in the VM and nothing is polled. Dropping the
//! listener removes its port files and ends the thread.
//!
//! The protocol is Mix's internal one (`@moduledoc false`): [`subscription_dirs`] covers
//! Elixir 1.18 (`mix_pubsub_<base64url(USER)>`) and 1.19–1.20 (`mix_pubsub_user<uid>`);
//! a project on an older Elixir, or a later change of the format, gives no events, and the
//! IDE falls back to the console output (`ide_mix::reload`). Input is untrusted (any local
//! process can connect): sizes are capped, the hash must be one of ours, decoding is
//! bounded, and the result is only displayed.

use std::io::{self, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use md5::{Digest, Md5};

use crate::helper::term::{NodeId, TermTree};

/// The frame tag Mix writes before each message.
pub const TAG: &[u8; 9] = b"mixpubsub";

/// Largest message accepted (a `modules_diff` of thousands of modules is a few hundred KiB).
pub const MAX_MESSAGE: u64 = 8 << 20;

/// How long a connection may take to send its header (as Mix's own subscriber).
const HEADER_TIMEOUT: Duration = Duration::from_secs(1);

/// What one compile notification says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModulesCompiled {
    /// The OTP application compiled (`:shop`), if given.
    pub app: Option<String>,
    /// The OS process that compiled (`System.pid/0`).
    pub os_pid: Option<u32>,
    /// Modules compiled again (`Elixir.ShopWeb.ProductHTML`).
    pub changed: Vec<String>,
    /// Modules new in this compile.
    pub added: Vec<String>,
    /// Modules removed.
    pub removed: Vec<String>,
}

impl ModulesCompiled {
    /// Modules changed, added or removed.
    pub fn module_count(&self) -> usize {
        self.changed.len() + self.added.len() + self.removed.len()
    }
}

/// A message from Mix's pub/sub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MixEvent {
    /// `{:modules_compiled, info}`: a set of the project's modules was compiled.
    ModulesCompiled(ModulesCompiled),
    /// `{:dep_compiled, info}`: a dependency was compiled.
    DepCompiled {
        /// The dependency's application.
        app: Option<String>,
        /// The OS process that compiled.
        os_pid: Option<u32>,
    },
}

/// One received event: which key's build path it was for, when it arrived, what it says.
#[derive(Clone, Debug)]
pub struct Received {
    /// Index into the keys given to [`Listener::start`].
    pub key: usize,
    /// When the message was read (on the listener thread).
    pub at: Instant,
    /// The message.
    pub event: MixEvent,
}

/// Decodes one message payload (`term_to_binary` output). `None` for anything that is not
/// one of the messages above (Mix may add others).
pub fn decode_message(payload: &[u8]) -> Option<MixEvent> {
    let t = TermTree::decode(payload).ok()?;
    let root = t.root();
    let [tag, info] = t.tuple(root) else {
        return None;
    };
    let (tag, info) = (*tag, *info);
    let app = t
        .map_get(info, "app")
        .and_then(|a| t.as_atom(a))
        .map(str::to_owned);
    let os_pid = t
        .map_get(info, "os_pid")
        .and_then(|p| t.as_binary(p))
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|s| s.trim().parse().ok());
    match t.as_atom(tag)? {
        "modules_compiled" => {
            let diff = t.map_get(info, "modules_diff")?;
            let names = |key: &str| -> Vec<String> {
                t.map_get(diff, key)
                    .map(|l| atoms(&t, l))
                    .unwrap_or_default()
            };
            Some(MixEvent::ModulesCompiled(ModulesCompiled {
                app,
                os_pid,
                changed: names("changed"),
                added: names("added"),
                removed: names("removed"),
            }))
        }
        "dep_compiled" => Some(MixEvent::DepCompiled { app, os_pid }),
        _ => None,
    }
}

fn atoms(t: &TermTree, list: NodeId) -> Vec<String> {
    t.list(list)
        .iter()
        .filter_map(|&n| t.as_atom(n))
        .map(str::to_owned)
        .collect()
}

/// The build-path keys Mix may use for `root`'s `env` build (`Mix.Project.build_path/1`):
/// `MIX_BUILD_PATH` as given (expanded against `root`), else `MIX_BUILD_ROOT` (or `_build`)
/// plus `/<env>`, for the root as given and as the OS resolves it (a VM's `File.cwd!`
/// resolves symlinks). Separators are `/`, as Elixir's `Path.expand` writes them; on Windows
/// both spellings of the drive letter are included (Erlang reports it in lower case).
pub fn build_keys(
    root: &Path,
    env: &str,
    mix_build_path: Option<&str>,
    mix_build_root: Option<&str>,
) -> Vec<String> {
    let mut roots = vec![root.to_path_buf()];
    if let Ok(c) = std::fs::canonicalize(root)
        && c != root
    {
        roots.push(c);
    }
    let mut keys: Vec<String> = Vec::new();
    for r in &roots {
        let r = slashes(&strip_verbatim(r));
        let key = match (mix_build_path, mix_build_root) {
            (Some(p), _) if !p.is_empty() => expand(&r, &slashes(Path::new(p))),
            (_, Some(b)) if !b.is_empty() => {
                let mut k = expand(&r, &slashes(Path::new(b)));
                k.push('/');
                k.push_str(env);
                k
            }
            _ => {
                let mut k = r.clone();
                k.push_str("/_build/");
                k.push_str(env);
                k
            }
        };
        push_unique(&mut keys, key.clone());
        if cfg!(windows) {
            push_unique(&mut keys, flip_drive(&key));
        }
    }
    keys
}

fn push_unique(keys: &mut Vec<String>, k: String) {
    if !keys.contains(&k) {
        keys.push(k);
    }
}

/// `\\?\C:\x` (from `canonicalize` on Windows) → `C:\x`.
fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => p.to_path_buf(),
    }
}

fn slashes(p: &Path) -> String {
    let s = p.to_string_lossy();
    let mut s = if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s.into_owned()
    };
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

/// `Path.expand(p)` with `cwd` as the working directory, for the common cases (absolute,
/// or relative with `.`/`..` parts).
fn expand(cwd: &str, p: &str) -> String {
    let absolute = p.starts_with('/') || p.as_bytes().get(1) == Some(&b':');
    let mut parts: Vec<&str> = Vec::new();
    let base = if absolute { p } else { cwd };
    let prefix_len = if p.as_bytes().get(1) == Some(&b':') || cwd.as_bytes().get(1) == Some(&b':') {
        2
    } else {
        0
    };
    let (prefix, base_rest) = base.split_at(prefix_len.min(base.len()));
    let rest = if absolute { "" } else { p };
    for seg in base_rest.split('/').chain(rest.split('/')) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let mut out = String::from(prefix);
    for s in parts {
        out.push('/');
        out.push_str(s);
    }
    if out.len() == prefix.len() {
        out.push('/');
    }
    out
}

fn flip_drive(k: &str) -> String {
    let b = k.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let c = b[0] as char;
        let flipped = if c.is_ascii_lowercase() {
            c.to_ascii_uppercase()
        } else {
            c.to_ascii_lowercase()
        };
        let mut s = String::with_capacity(k.len());
        s.push(flipped);
        s.push_str(&k[1..]);
        s
    } else {
        k.to_owned()
    }
}

/// `md5(key)`, the hash Mix puts in every frame and in the directory name.
pub fn key_hash(key: &str) -> [u8; 16] {
    let mut h = Md5::new();
    h.update(key.as_bytes());
    h.finalize().into()
}

/// Base64url without padding (Elixir's `Base.url_encode64(_, padding: false)`).
pub fn base64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        let take = c.len() + 1;
        for i in 0..take {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// Elixir's `System.tmp_dir/0`: the first of `TMPDIR`, `TEMP`, `TMP` that is a directory,
/// else `/tmp` (Unix).
pub fn tmp_dir(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    for v in ["TMPDIR", "TEMP", "TMP"] {
        if let Some(d) = var(v).filter(|d| !d.is_empty())
            && Path::new(&d).is_dir()
        {
            return Some(PathBuf::from(d));
        }
    }
    if cfg!(unix) {
        return Some(PathBuf::from("/tmp"));
    }
    None
}

/// The user's directories under `tmp` that Mix may list for `key`: Elixir 1.19+
/// (`mix_pubsub_user<uid>`, `uid` as `File.stat/1` reports it for a new file: 0 on
/// Windows) and 1.18 (`mix_pubsub_<base64url(USER or "default")>`).
pub fn subscription_dirs(
    tmp: &Path,
    key: &str,
    uid: Option<u32>,
    user: Option<&str>,
) -> Vec<PathBuf> {
    let hash = base64url(&key_hash(key));
    let mut users: Vec<String> = Vec::new();
    let mut a = String::from("mix_pubsub_user");
    if let Some(u) = uid {
        a.push_str(&u.to_string());
    }
    users.push(a);
    let mut b = String::from("mix_pubsub_");
    b.push_str(&base64url(user.unwrap_or("default").as_bytes()));
    users.push(b);
    users.into_iter().map(|u| tmp.join(u).join(&hash)).collect()
}

/// The uid Mix detects (`Mix.Utils.detect_user_id!/0`: the owner of a file it creates in the
/// temporary directory).
pub fn detect_uid(tmp: &Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let mut name = String::from(".iridis_uid_check_");
        name.push_str(&std::process::id().to_string());
        let p = tmp.join(name);
        std::fs::File::create(&p).ok()?;
        let uid = std::fs::metadata(&p).ok().map(|m| m.uid());
        let _ = std::fs::remove_file(&p);
        uid
    }
    #[cfg(not(unix))]
    {
        let _ = tmp;
        Some(0)
    }
}

/// A subscription to Mix's compile notifications for some build paths. See the module docs.
pub struct Listener {
    port: u16,
    files: Vec<PathBuf>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("port", &self.port)
            .field("files", &self.files)
            .finish()
    }
}

impl Listener {
    /// Listens for the build paths `keys` (see [`build_keys`]) in the directories Mix uses
    /// under the current environment's temporary directory; `sink` is called on the
    /// listener's thread for each event.
    pub fn start(
        keys: &[String],
        sink: impl FnMut(Received) + Send + 'static,
    ) -> io::Result<Listener> {
        let tmp = tmp_dir(|v| std::env::var(v).ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no temporary directory"))?;
        let uid = detect_uid(&tmp);
        let user = std::env::var("USER").ok();
        let dirs: Vec<Vec<PathBuf>> = keys
            .iter()
            .map(|k| subscription_dirs(&tmp, k, uid, user.as_deref()))
            .collect();
        Listener::start_in(keys, &dirs, sink)
    }

    /// [`start`](Self::start) with the directories given (tests): `dirs[i]` are key `i`'s.
    pub fn start_in(
        keys: &[String],
        dirs: &[Vec<PathBuf>],
        mut sink: impl FnMut(Received) + Send + 'static,
    ) -> io::Result<Listener> {
        let sock = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let port = sock.local_addr()?.port();
        let mut files = Vec::new();
        let mut port_name = String::from("port_");
        port_name.push_str(&port.to_string());
        for ds in dirs {
            for d in ds {
                if std::fs::create_dir_all(d).is_ok() {
                    let f = d.join(&port_name);
                    if std::fs::File::create(&f).is_ok() {
                        files.push(f);
                    }
                }
            }
        }
        if files.is_empty() {
            return Err(io::Error::other(
                "could not create a subscription file for Mix's compile events",
            ));
        }
        let hashes: Vec<[u8; 16]> = keys.iter().map(|k| key_hash(k)).collect();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let thread = std::thread::Builder::new()
            .name("iridis-mix-events".into())
            .spawn(move || {
                let mut buf = Vec::new();
                for conn in sock.incoming() {
                    if st.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut c) = conn else { continue };
                    let Some(key) = read_frame(&mut c, &hashes, &mut buf) else {
                        continue;
                    };
                    let at = Instant::now();
                    if let Some(event) = decode_message(&buf) {
                        sink(Received { key, at, event });
                    }
                }
            })?;
        Ok(Listener {
            port,
            files,
            stop,
            thread: Some(thread),
        })
    }

    /// The loopback port listened on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The subscription files written (one per key and directory format).
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }
}

/// Reads one frame into `buf`; the key index whose hash it carries.
fn read_frame(c: &mut TcpStream, hashes: &[[u8; 16]], buf: &mut Vec<u8>) -> Option<usize> {
    c.set_read_timeout(Some(HEADER_TIMEOUT)).ok()?;
    let mut head = [0u8; 9 + 16 + 8];
    c.read_exact(&mut head).ok()?;
    if &head[..9] != TAG {
        return None;
    }
    let hash: [u8; 16] = head[9..25].try_into().ok()?;
    let key = hashes.iter().position(|h| *h == hash)?;
    let size = u64::from_be_bytes(head[25..33].try_into().ok()?);
    if size > MAX_MESSAGE {
        return None;
    }
    c.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    buf.clear();
    buf.reserve(size as usize);
    c.take(size).read_to_end(buf).ok()?;
    (buf.len() as u64 == size).then_some(key)
}

impl Drop for Listener {
    fn drop(&mut self) {
        for f in &self.files {
            let _ = std::fs::remove_file(f);
        }
        self.stop.store(true, Ordering::Release);
        // Wake the accept.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)),
            Duration::from_millis(200),
        );
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Writes one frame as Mix's publisher does (tests and the example).
pub fn send_frame(port: u16, key: &str, payload: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    let mut f = Vec::with_capacity(33 + payload.len());
    f.extend_from_slice(TAG);
    f.extend_from_slice(&key_hash(key));
    f.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    f.extend_from_slice(payload);
    s.write_all(&f)?;
    // The listener may already have read the frame and closed: it drops a frame for
    // another key unread, which resets the connection, and a loaded machine can deliver
    // that reset before this shutdown (ENOTCONN). The frame was sent either way.
    match s.shutdown(std::net::Shutdown::Both) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotConnected | io::ErrorKind::ConnectionReset
            ) =>
        {
            Ok(())
        }
        r => r,
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_macros)] // HOT-OK: test code, not a hot path.
mod tests {
    use super::*;
    use crate::helper::term::EtfWriter;

    /// `term_to_binary` of the message Elixir 1.20.5 sent for one changed template
    /// (captured from a running `mix phx.server` of fixtures/phoenix).
    fn sample(os_pid: &str, changed: &[&str]) -> Vec<u8> {
        let mut w = EtfWriter::new();
        w.tuple(2).atom("modules_compiled").map(4);
        w.atom("os_pid").binary(os_pid.as_bytes());
        w.atom("app").atom("shop");
        w.atom("scm").atom("Elixir.Mix.SCM.Path");
        w.atom("modules_diff").map(4);
        w.atom("timestamp").int(1_797_632_919);
        w.atom("removed").list(0);
        w.atom("added").list(0);
        w.atom("changed").list(changed.len() as u32);
        for c in changed {
            w.atom(c);
        }
        if !changed.is_empty() {
            w.nil();
        }
        w.finish()
    }

    #[test]
    fn decodes_modules_compiled() {
        let ev = decode_message(&sample("2104356", &["Elixir.ShopWeb.ProductHTML"])).unwrap();
        assert_eq!(
            ev,
            MixEvent::ModulesCompiled(ModulesCompiled {
                app: Some("shop".into()),
                os_pid: Some(2_104_356),
                changed: vec!["Elixir.ShopWeb.ProductHTML".into()],
                added: vec![],
                removed: vec![],
            })
        );
    }

    #[test]
    fn decodes_the_captured_frame() {
        // Bytes 33.. of the frame Elixir 1.20.5 / OTP 29 wrote (head of the payload).
        let head: &[u8] =
            b"\x83h\x02w\x10modules_compiledt\x00\x00\x00\x04w\x06os_pidm\x00\x00\x00\x072104356";
        assert!(sample("2104356", &["X"]).starts_with(head));
    }

    #[test]
    fn ignores_other_messages_and_garbage() {
        let mut w = EtfWriter::new();
        w.tuple(2).atom("something_new").map(0);
        assert_eq!(decode_message(&w.finish()), None);
        assert_eq!(decode_message(b"\x83garbage"), None);
        assert_eq!(decode_message(b""), None);
        let mut w = EtfWriter::new();
        w.tuple(2).atom("dep_compiled").map(1);
        w.atom("app").atom("jason");
        assert_eq!(
            decode_message(&w.finish()),
            Some(MixEvent::DepCompiled {
                app: Some("jason".into()),
                os_pid: None
            })
        );
    }

    #[test]
    fn hash_and_directory_match_mix() {
        // From a real run: Mix created /tmp/mix_pubsub_user1000/-Jmg9DPNUNbN8Yv7Cjjlwg for
        // this build path.
        let key = "/tmp/claude-1000/s/780932467881/scratchpad/c10/phx/_build/dev";
        assert_eq!(base64url(&key_hash(key)), "-Jmg9DPNUNbN8Yv7Cjjlwg");
        let dirs = subscription_dirs(Path::new("/tmp"), key, Some(1000), Some("sinner"));
        assert_eq!(
            dirs[0],
            Path::new("/tmp/mix_pubsub_user1000/-Jmg9DPNUNbN8Yv7Cjjlwg")
        );
        // 1.18: base64url("sinner") = "c2lubmVy".
        assert_eq!(
            dirs[1],
            Path::new("/tmp/mix_pubsub_c2lubmVy/-Jmg9DPNUNbN8Yv7Cjjlwg")
        );
        assert_eq!(base64url(b"default"), "ZGVmYXVsdA");
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"a"), "YQ");
    }

    #[test]
    fn build_keys_follow_mix_build_path() {
        let root = Path::new("/nonexistent/iridis-c10/shop");
        assert_eq!(
            build_keys(root, "dev", None, None),
            vec!["/nonexistent/iridis-c10/shop/_build/dev".to_owned()]
        );
        assert_eq!(
            build_keys(root, "test", None, Some("../shared")),
            vec!["/nonexistent/iridis-c10/shared/test".to_owned()]
        );
        assert_eq!(
            build_keys(root, "dev", Some("/opt/b/./x/"), None),
            vec!["/opt/b/x".to_owned()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn build_keys_include_the_resolved_root() {
        let dir = std::env::temp_dir().join(format!("iridis-c10-keys-{}", std::process::id()));
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = dir.join("link");
        let _ = std::os::unix::fs::symlink(&real, &link);
        let keys = build_keys(&link, "dev", None, None);
        let real_c = std::fs::canonicalize(&real).unwrap();
        assert_eq!(keys.len(), 2);
        assert!(keys[1].starts_with(&*real_c.to_string_lossy()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listener_receives_frames_for_its_keys_only() {
        let dir = std::env::temp_dir().join(format!("iridis-c10-listen-{}", std::process::id()));
        let keys = vec!["/p/_build/dev".to_owned(), "/q/_build/dev".to_owned()];
        let dirs = vec![vec![dir.join("a")], vec![dir.join("b")]];
        let (tx, rx) = std::sync::mpsc::channel();
        let l = Listener::start_in(&keys, &dirs, move |r| {
            let _ = tx.send(r);
        })
        .unwrap();
        assert_eq!(l.files().len(), 2);
        let port_file = dir.join("a").join(format!("port_{}", l.port()));
        assert!(port_file.exists());
        // Wrong key: dropped. Garbage: dropped. Then a good one for key 1.
        send_frame(l.port(), "/other/_build/dev", &sample("1", &["A"])).unwrap();
        {
            use std::io::Write as _;
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, l.port())).unwrap();
            s.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
        }
        send_frame(l.port(), &keys[1], &sample("42", &["Elixir.A", "Elixir.B"])).unwrap();
        let r = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(r.key, 1);
        let MixEvent::ModulesCompiled(m) = r.event else {
            panic!("{:?}", r.event)
        };
        assert_eq!(m.os_pid, Some(42));
        assert_eq!(m.module_count(), 2);
        assert!(rx.try_recv().is_err());
        drop(l);
        assert!(!port_file.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
