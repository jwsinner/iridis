//! Test helpers: self-deleting temporary directories with fake executables.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A fresh directory under the system temp dir, removed on drop.
pub(crate) struct TempDir {
    root: PathBuf,
}

impl TempDir {
    pub(crate) fn new(tag: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("ide-mix-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // Canonical, so comparisons with canonicalized tool paths hold (macOS /var → /private/var).
        let root = crate::search::real_path(&root);
        Self { root }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.root
    }

    pub(crate) fn mkdir(&self, rel: &str) -> PathBuf {
        let p = self.root.join(rel);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    pub(crate) fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.root.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, content).unwrap();
        p
    }

    /// Writes an executable script (mode 755 on Unix).
    ///
    /// On Unix the file is written by a `sh` child, never through a descriptor of this
    /// (multi-threaded) test process: a test thread that forks while such a descriptor is
    /// open hands it to its child until the child execs, and executing the script then
    /// fails with ETXTBSY ("Text file busy"). That flaked `ide-proc`'s epmd test under load.
    pub(crate) fn write_exec(&self, rel: &str, content: &str) -> PathBuf {
        #[cfg(unix)]
        {
            use std::io::Write as _;
            let p = self.root.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            let mut child = std::process::Command::new("/bin/sh")
                .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
                .arg(&p)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(content.as_bytes())
                .unwrap();
            assert!(child.wait().unwrap().success(), "writing {}", p.display());
            p
        }
        #[cfg(not(unix))]
        self.write(rel, content)
    }

    /// A fake OTP installation at `rel` (`bin/erl`, `releases/<major>/OTP_VERSION`,
    /// `releases/start_erl.data`), returning its bin directory.
    pub(crate) fn fake_otp(&self, rel: &str, full: &str, erts: &str) -> PathBuf {
        let major = full.split('.').next().unwrap();
        self.write(
            &format!("{rel}/releases/{major}/OTP_VERSION"),
            &format!("{full}\n"),
        );
        self.write(
            &format!("{rel}/releases/start_erl.data"),
            &format!("{erts} {major}\n"),
        );
        self.mkdir(&format!("{rel}/erts-{erts}/bin"));
        if cfg!(windows) {
            self.write(&format!("{rel}/bin/erl.exe"), "");
        } else {
            self.write_exec(&format!("{rel}/bin/erl"), "#!/bin/sh\nexit 0\n");
        }
        self.root.join(rel).join("bin")
    }

    /// A fake Elixir installation at `rel` (`bin/elixir`, `bin/mix`, `bin/iex`, `VERSION`,
    /// `lib/elixir/ebin/elixir.app`). On Unix `elixir` is a script that answers the toolchain
    /// probe with the given values; returns the bin directory.
    pub(crate) fn fake_elixir(
        &self,
        rel: &str,
        version: &str,
        probe_line: Option<&str>,
    ) -> PathBuf {
        self.write(&format!("{rel}/VERSION"), &format!("{version}\n"));
        self.write(
            &format!("{rel}/lib/elixir/ebin/elixir.app"),
            &format!("{{application,elixir,\n    [{{description,\"elixir\"}},\n     {{vsn,\"{version}\"}},\n"),
        );
        for tool in ["elixir", "mix", "iex"] {
            if cfg!(windows) {
                self.write(&format!("{rel}/bin/{tool}.bat"), "@echo off\r\n");
            } else {
                let body = match (tool, probe_line) {
                    ("elixir", Some(line)) => format!("#!/bin/sh\nprintf '%s\\n' '{line}'\n"),
                    _ => "#!/bin/sh\nexit 0\n".to_owned(),
                };
                self.write_exec(&format!("{rel}/bin/{tool}"), &body);
            }
        }
        self.root.join(rel).join("bin")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
