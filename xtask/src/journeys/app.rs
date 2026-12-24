//! One Iridis process under test: started with gpui-kit's stdin driver (input, as a user's)
//! and the journey probe (state, `IRIDIS_JOURNEY_STATE`; ADR 0620), its stderr log in a
//! file. Every wait has a deadline and fails with what the app last showed.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::util::Res;

/// How to start the app.
#[derive(Clone)]
pub struct AppSpec {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// The run's directory: `data/` (IRIDIS_DATA_DIR), `state.json`, `app.log` go here.
    pub dir: PathBuf,
    pub env: Vec<(String, String)>,
    pub display: Option<String>,
}

impl AppSpec {
    pub fn data_dir(&self) -> PathBuf {
        self.dir.join("data")
    }
    pub fn state_path(&self) -> PathBuf {
        self.dir.join("state.json")
    }
    /// The log of the `n`-th start (0-based) in this directory.
    pub fn log_path(&self, n: u32) -> PathBuf {
        self.dir.join(format!("app-{n}.log"))
    }
}

/// The process under test.
enum Under {
    /// A child of this harness.
    Child(Child),
    /// Linux: the foreground job of `bash -i` in a terminal (`script`'s pty), as a user
    /// starts it from a terminal window ([`App::start_in_terminal`]). `term` is `script`;
    /// the job writes Iridis's exit code to `status`.
    #[cfg(target_os = "linux")]
    Terminal { term: Child, status: PathBuf },
}

/// A running app.
pub struct App {
    under: Under,
    stdin: Option<Box<dyn std::io::Write + Send>>,
    replies: Receiver<String>,
    state_path: PathBuf,
    pub log: PathBuf,
    pub pid: u32,
    /// Driver commands that failed (the stdin driver then exits with 1 on `quit`).
    pub failed_commands: u32,
    /// The journey's step log (for the report).
    pub steps: Vec<String>,
    /// Every descendant process seen while waiting (the reaping checks).
    pub seen: Vec<super::procs::Proc>,
    started: Instant,
}

/// The default deadline of a driver command.
const CMD_TIMEOUT: Duration = Duration::from_secs(90);

impl App {
    /// Starts the app; `n` numbers the starts in the same directory (its log file).
    pub fn start(spec: &AppSpec, n: u32) -> Res<App> {
        std::fs::create_dir_all(spec.data_dir()).map_err(|e| e.to_string())?;
        let state_path = spec.state_path();
        let _ = std::fs::remove_file(&state_path);
        let log = spec.log_path(n);
        let log_file =
            std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        let mut c = Command::new(&spec.exe);
        c.args(&spec.args)
            .current_dir(&spec.cwd)
            .envs(app_env(spec))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log_file);
        let mut child = c
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", spec.exe.display()))?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let rx = read_replies(stdout);
        let pid = child.id();
        Ok(App {
            stdin: child
                .stdin
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Write + Send>),
            under: Under::Child(child),
            replies: rx,
            state_path,
            log,
            pid,
            failed_commands: 0,
            steps: Vec::new(),
            seen: Vec::new(),
            started: Instant::now(),
        })
    }

    /// Starts the app as a user does from a terminal window (Linux): `bash -i` runs in a
    /// pseudo-terminal (`script`), and Iridis is its foreground job, in a process group of
    /// its own that the terminal's hangup reaches. The driver talks through two FIFOs
    /// (the job's input and output), so the terminal is the job's only by being its
    /// controlling one. [`Self::close_terminal`] closes the window.
    #[cfg(target_os = "linux")]
    pub fn start_in_terminal(spec: &AppSpec, n: u32) -> Res<App> {
        std::fs::create_dir_all(spec.data_dir()).map_err(|e| e.to_string())?;
        let state_path = spec.state_path();
        let _ = std::fs::remove_file(&state_path);
        let log = spec.log_path(n);
        let tty = spec.dir.join(format!("terminal-{n}"));
        std::fs::create_dir_all(&tty).map_err(|e| e.to_string())?;
        let (fin, fout, status) = (tty.join("in"), tty.join("out"), tty.join("status"));
        for f in [&fin, &fout, &status] {
            let _ = std::fs::remove_file(f);
        }
        for f in [&fin, &fout] {
            let ok = Command::new("mkfifo")
                .arg(f)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                return Err(format!("mkfifo {}", f.display()));
            }
        }
        // Read and write both: opening does not wait for the other end, and the job's
        // input never ends (an end would be the driver's quit).
        let open = |p: &Path| {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(p)
                .map_err(|e| format!("{}: {e}", p.display()))
        };
        let input = open(&fin)?;
        let output = open(&fout)?;
        let q = |p: &str| format!("'{}'", p.replace('\'', "'\\''"));
        let mut line = String::from("( trap true HUP; ");
        line.push_str(&q(&spec.exe.to_string_lossy()));
        for a in &spec.args {
            line.push(' ');
            line.push_str(&q(a));
        }
        // The subshell waits for Iridis through both hangups (its trap is not inherited:
        // exec resets it) and writes its exit code.
        line.push_str(&format!(
            " <{} >{} 2>{}; echo $? >{} )\n",
            q(&fin.to_string_lossy()),
            q(&fout.to_string_lossy()),
            q(&log.to_string_lossy()),
            q(&status.to_string_lossy())
        ));
        let screen = std::fs::File::create(tty.join("screen.txt")).map_err(|e| e.to_string())?;
        // `script` runs `$SHELL -c`: `exec` makes the interactive bash the session leader,
        // as a terminal window's shell is (the one the hangup reaches, which passes it on).
        let mut term = Command::new("script")
            .args(["-qfc", "exec bash --norc --noprofile -i", "/dev/null"])
            .current_dir(&spec.cwd)
            .envs(app_env(spec))
            .env("SHELL", "/bin/bash")
            .env("HISTFILE", "/dev/null")
            .env("PS1", "$ ")
            .env("TERM", "dumb")
            .stdin(Stdio::piped())
            .stdout(screen)
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start script (util-linux): {e}"))?;
        let mut keys = term.stdin.take().ok_or("no terminal input")?;
        keys.write_all(line.as_bytes())
            .and_then(|()| keys.flush())
            .map_err(|e| format!("typing into the terminal: {e}"))?;
        // Iridis among the terminal's descendants.
        let exe = spec.exe.to_string_lossy().into_owned();
        let deadline = Instant::now() + Duration::from_secs(30);
        let pid = loop {
            if let Some(p) = super::procs::descendants(term.id())
                .into_iter()
                .find(|p| p.args.starts_with(&exe))
            {
                break p.pid;
            }
            if Instant::now() > deadline {
                let _ = term.kill();
                let _ = term.wait();
                return Err("the terminal did not start Iridis within 30 s".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let leader = super::procs::table()
            .into_iter()
            .find(|p| p.ppid == term.id())
            .map(|p| p.args)
            .unwrap_or_default();
        Ok(App {
            stdin: Some(Box::new(input)),
            under: Under::Terminal {
                term,
                status: status.clone(),
            },
            replies: read_replies(output),
            state_path,
            log,
            pid,
            failed_commands: 0,
            steps: vec![format!(
                "in a terminal: {leader:?} leads the session, Iridis {pid} is its foreground job"
            )],
            seen: Vec::new(),
            started: Instant::now(),
        })
    }

    /// Closes the terminal Iridis runs in, as closing its window does: the terminal program
    /// ends (`kill -9`), the pseudo-terminal hangs up, bash passes `SIGHUP` to its jobs and
    /// exits, and the kernel sends `SIGHUP` to the foreground job again.
    #[cfg(target_os = "linux")]
    pub fn close_terminal(&mut self) -> Res<()> {
        super::track_descendants(self.pid, &mut self.seen);
        let Under::Terminal { term, .. } = &mut self.under else {
            return Err("not started in a terminal".into());
        };
        let id = term.id();
        term.kill().map_err(|e| e.to_string())?;
        let _ = term.wait();
        self.step(&format!(
            "the terminal closed (kill -9 {id}, its pty hung up)"
        ));
        Ok(())
    }

    /// Whether the app has exited, and how.
    fn try_exit(&mut self) -> Res<Option<ExitStatus>> {
        match &mut self.under {
            Under::Child(c) => c.try_wait().map_err(|e| e.to_string()),
            #[cfg(target_os = "linux")]
            Under::Terminal { term, status } => {
                let _ = term.try_wait();
                let Ok(text) = std::fs::read_to_string(&*status) else {
                    return Ok(None);
                };
                let Ok(code) = text.trim().parse::<i32>() else {
                    return Ok(None);
                };
                use std::os::unix::process::ExitStatusExt as _;
                Ok(Some(ExitStatus::from_raw((code & 0xff) << 8)))
            }
        }
    }

    /// Notes a step (printed and kept for the report).
    pub fn step(&mut self, what: &str) {
        let line = format!("{:>7.1}s  {what}", self.started.elapsed().as_secs_f64());
        println!("    {line}");
        self.steps.push(line);
    }

    /// Sends one driver command and returns its reply (`ok` false included).
    pub fn cmd(&mut self, line: &str) -> Res<Value> {
        self.cmd_within(line, CMD_TIMEOUT)
    }

    fn cmd_within(&mut self, line: &str, timeout: Duration) -> Res<Value> {
        let stdin = self.stdin.as_mut().ok_or("the driver's stdin is closed")?;
        writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("driver: cannot send {line:?}: {e} (did the app exit?)"))?;
        match self.replies.recv_timeout(timeout) {
            Ok(reply) => {
                let v: Value = serde_json::from_str(&reply)
                    .map_err(|e| format!("driver: bad reply to {line:?}: {reply:?} ({e})"))?;
                if v["ok"] != Value::Bool(true) {
                    self.failed_commands += 1;
                }
                Ok(v)
            }
            Err(RecvTimeoutError::Timeout) => Err(format!(
                "driver: no reply to {line:?} within {} s",
                timeout.as_secs()
            )),
            Err(RecvTimeoutError::Disconnected) => Err(format!(
                "driver: the app closed its output before answering {line:?}{}",
                self.exit_note()
            )),
        }
    }

    fn exit_note(&mut self) -> String {
        match self.try_exit() {
            Ok(Some(st)) => format!(" (exited: {st})"),
            _ => String::new(),
        }
    }

    /// Sends a command that must succeed.
    pub fn ok(&mut self, line: &str) -> Res<Value> {
        let v = self.cmd(line)?;
        if v["ok"] == Value::Bool(true) {
            Ok(v)
        } else {
            Err(format!("driver: {line:?} failed: {}", v["error"]))
        }
    }

    /// Keystrokes (`secondary-s`, `enter`, …).
    pub fn key(&mut self, keys: &str) -> Res<()> {
        self.ok(&format!("key {keys}")).map(drop)
    }

    /// Types text into the focused element (newlines as Enter presses).
    pub fn type_text(&mut self, text: &str) -> Res<()> {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.key("enter")?;
            }
            if !line.is_empty() {
                self.ok(&format!("type {line}"))?;
            }
        }
        Ok(())
    }

    /// Clicks the element with this id (`np-create`).
    pub fn click_id(&mut self, id: &str) -> Res<()> {
        self.ok(&format!("click id:{id}")).map(drop)
    }

    /// Clicks a visible element `id` 12 px in from its left edge, on its vertical centre
    /// (a table row whose centre is a link of its own).
    pub fn click_left(&mut self, id: &str) -> Res<()> {
        let e = self.wait_find(&format!("id:{id}"), Duration::from_secs(60))?;
        let b = &e["bounds"];
        let x = b["x"].as_f64().unwrap_or(0.0) + 12.0;
        let y = b["y"].as_f64().unwrap_or(0.0) + b["height"].as_f64().unwrap_or(0.0) / 2.0;
        self.ok(&format!("click {x:.0} {y:.0}")).map(drop)
    }

    /// Waits until a visible element `id` is enabled, then clicks it.
    pub fn click_when_enabled(&mut self, id: &str, timeout: Duration) -> Res<()> {
        self.wait_enabled(id, timeout)?;
        self.click_id(id)
    }

    /// Waits until a visible element `id` is enabled.
    pub fn wait_enabled(&mut self, id: &str, timeout: Duration) -> Res<()> {
        self.wait_find(&format!("id:{id}"), timeout)?;
        let deadline = Instant::now() + timeout;
        loop {
            let e = self.find(&format!("id:{id}"))?;
            if e.iter()
                .any(|e| e["visible"] == Value::Bool(true) && e["disabled"] != Value::Bool(true))
            {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "{id} never became enabled within {} s",
                    timeout.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// The elements matching a selector (`id:x`, `role:button label:Save`).
    pub fn find(&mut self, selector: &str) -> Res<Vec<Value>> {
        let v = self.ok(&format!("find {selector}"))?;
        Ok(v["elements"].as_array().cloned().unwrap_or_default())
    }

    /// Waits until a visible element matches `selector`.
    pub fn wait_find(&mut self, selector: &str, timeout: Duration) -> Res<Value> {
        let deadline = Instant::now() + timeout;
        loop {
            let found = self.find(selector)?;
            if let Some(e) = found.iter().find(|e| e["visible"] == Value::Bool(true)) {
                return Ok(e.clone());
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "no visible element matched {selector} within {} s",
                    timeout.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Lets the app draw `n` frames.
    pub fn frames(&mut self, n: u32) -> Res<()> {
        self.ok(&format!("frame {n}")).map(drop)
    }

    /// Runs a command palette entry by its exact name.
    pub fn palette(&mut self, name: &str) -> Res<()> {
        self.step(&format!("palette: {name}"));
        self.key("secondary-shift-p")?;
        self.frames(2)?;
        let open = self
            .find("role:textinput")?
            .iter()
            .any(|e| e["label"] == "Type a command…" && e["visible"] == Value::Bool(true));
        if !open {
            return Err(format!(
                "the command palette did not open for {name:?} (keyboard focus lost?)"
            ));
        }
        self.ok(&format!("type {name}"))?;
        self.frames(3)?;
        self.key("enter")?;
        self.frames(2)
    }

    /// Runs one of Iridis's own driver commands (ADR 1170: `debug-test-at-cursor`,
    /// `close-terminal <id>`, `close-view`), for what gpui-kit's driver cannot click: the
    /// line goes to `<state>.cmd` by rename, and the probe's `driver_cmds` counts it done.
    pub fn driver(&mut self, line: &str) -> Res<()> {
        self.step(&format!("driver command: {line}"));
        let done = |s: &Value| s["driver_cmds"]["done"].as_u64().unwrap_or(0);
        let error = |s: &Value| s["driver_cmds"]["error"].clone();
        let before = self.state().ok_or("no probe state")?;
        if before["driver_cmds"].is_null() {
            return Err("the app has no driver commands (build it with --features driver)".into());
        }
        let (n, err) = (done(&before), error(&before));
        let cmd = self.state_path.with_extension("cmd");
        let tmp = self.state_path.with_extension("cmd.tmp");
        std::fs::write(&tmp, format!("{line}\n"))
            .and_then(|()| std::fs::rename(&tmp, &cmd))
            .map_err(|e| format!("{}: {e}", cmd.display()))?;
        let st = self.wait_state(&format!("{line} ran"), Duration::from_secs(30), move |s| {
            done(s) > n
        })?;
        if error(&st) != err {
            return Err(format!("driver command failed: {}", error(&st)));
        }
        Ok(())
    }

    /// The probe's last snapshot.
    pub fn state(&self) -> Option<Value> {
        let text = std::fs::read_to_string(&self.state_path).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Waits until `pred` holds on the probe's snapshot.
    pub fn wait_state(
        &mut self,
        what: &str,
        timeout: Duration,
        pred: impl Fn(&Value) -> bool,
    ) -> Res<Value> {
        self.step(&format!("wait: {what}"));
        let deadline = Instant::now() + timeout;
        let mut n = 0u32;
        loop {
            if n.is_multiple_of(5) {
                super::track_descendants(self.pid, &mut self.seen);
            }
            n += 1;
            if let Some(s) = self.state()
                && pred(&s)
            {
                super::track_descendants(self.pid, &mut self.seen);
                return Ok(s);
            }
            if let Ok(Some(st)) = self.try_exit() {
                return Err(format!("{what}: the app exited ({st}) while waiting"));
            }
            if Instant::now() > deadline {
                let last = self
                    .state()
                    .map_or_else(|| "none".to_owned(), |s| summary(&s));
                return Err(format!(
                    "{what}: not reached within {} s; last state: {last}",
                    timeout.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The app's log so far.
    pub fn log_text(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// How many log lines contain `needle` so far.
    pub fn log_count(&self, needle: &str) -> usize {
        self.log_text()
            .lines()
            .filter(|l| l.contains(needle))
            .count()
    }

    /// Waits until more than `seen` log lines contain `needle`.
    pub fn wait_log_after(&mut self, needle: &str, seen: usize, timeout: Duration) -> Res<()> {
        self.step(&format!("wait for log: {needle}"));
        let deadline = Instant::now() + timeout;
        loop {
            if self.log_count(needle) > seen {
                return Ok(());
            }
            if let Ok(Some(st)) = self.try_exit() {
                return Err(format!("log {needle:?}: the app exited ({st})"));
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "log {needle:?}: not seen within {} s",
                    timeout.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Quits through the app's own Quit command (Ctrl/Cmd+Q) and waits for the exit.
    pub fn quit(&mut self, timeout: Duration) -> Res<ExitStatus> {
        super::track_descendants(self.pid, &mut self.seen);
        self.step("quit (Quit command)");
        // The reply may never come: the app may exit while answering.
        let _ = self.cmd_within("key secondary-q", Duration::from_secs(10));
        self.wait_exit(timeout)
    }

    /// Quits like [`Self::quit`]; if Iridis asks first because work still runs (ADR
    /// 1250), answers Quit. Returns the exit and the question, if one was asked.
    pub fn quit_answering(&mut self, timeout: Duration) -> Res<(ExitStatus, Option<String>)> {
        super::track_descendants(self.pid, &mut self.seen);
        self.step("quit (Quit command; answering a question about running work)");
        let _ = self.cmd_within("key secondary-q", Duration::from_secs(10));
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(st) = self.try_exit()? {
                self.stdin = None;
                return Ok((st, None));
            }
            let asked = self.state().and_then(|s| {
                (s["shown"]["quit_answer"] == "" && s["dialog"] == Value::Bool(true))
                    .then(|| s["shown"]["quit_question"].as_str().map(str::to_owned))
                    .flatten()
            });
            if let Some(q) = asked {
                self.click_to_exit("quit-confirm");
                return Ok((self.wait_exit(timeout)?, Some(q)));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok((self.wait_exit(timeout)?, None))
    }

    /// Clicks element `id` whose answer quits the app: the reply may never come.
    pub fn click_to_exit(&mut self, id: &str) {
        super::track_descendants(self.pid, &mut self.seen);
        self.step(&format!("click {id} (the app exits)"));
        let _ = self.cmd_within(&format!("click id:{id}"), Duration::from_secs(10));
    }

    /// Waits for the process to exit.
    pub fn wait_exit(&mut self, timeout: Duration) -> Res<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(st) = self.try_exit()? {
                self.stdin = None;
                return Ok(st);
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "the app did not exit within {} s",
                    timeout.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Whether the process is still running.
    pub fn running(&mut self) -> bool {
        matches!(self.try_exit(), Ok(None))
    }

    /// SIGKILL (Unix) / TerminateProcess (Windows) on this app, by its pid: a crash.
    pub fn kill(&mut self) -> Res<()> {
        super::track_descendants(self.pid, &mut self.seen);
        self.step(&format!("kill -9 {}", self.pid));
        self.stop();
        Ok(())
    }

    /// Sends `sig` (`TERM`, `HUP`, `INT`) to this app, by its pid, as the system does when it
    /// ends a session or the terminal that started it closes (Unix only).
    pub fn signal(&mut self, sig: &str) -> Res<()> {
        super::track_descendants(self.pid, &mut self.seen);
        self.step(&format!("kill -{sig} {}", self.pid));
        self.send(sig)
    }

    fn send(&self, sig: &str) -> Res<()> {
        let st = Command::new("kill")
            .args([format!("-{sig}"), self.pid.to_string()])
            .status()
            .map_err(|e| format!("kill -{sig}: {e}"))?;
        if !st.success() {
            return Err(format!("kill -{sig} {}: {st}", self.pid));
        }
        Ok(())
    }

    /// Sends `sigs` one after another, about `gap` apart (a closed terminal: bash's
    /// `SIGHUP`, then the kernel's; a logout: `SIGTERM`, then `SIGHUP`). Returns the gaps
    /// as sent.
    pub fn signals(&mut self, sigs: &[&str], gap: Duration) -> Res<Vec<Duration>> {
        super::track_descendants(self.pid, &mut self.seen);
        self.step(&format!(
            "kill -{} {}, {} ms apart",
            sigs.join(", then -"),
            self.pid,
            gap.as_millis()
        ));
        let mut gaps = Vec::new();
        let mut last: Option<Instant> = None;
        for sig in sigs {
            if last.is_some() {
                std::thread::sleep(gap);
            }
            self.send(sig)?;
            let now = Instant::now();
            if let Some(t) = last {
                gaps.push(now - t);
            }
            last = Some(now);
        }
        Ok(gaps)
    }

    /// A screenshot of the X screen (Linux under Xvfb, ImageMagick's `import`; best effort).
    pub fn screenshot(&mut self, display: Option<&str>, path: &Path) {
        let Some(d) = display else { return };
        let ok = Command::new("import")
            .args(["-display", d, "-window", "root"])
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            self.step(&format!("screenshot {}", path.display()));
        }
    }
}

impl App {
    /// Ends the app (and its terminal) at once, if it still runs.
    fn stop(&mut self) {
        match &mut self.under {
            Under::Child(c) => {
                if matches!(c.try_wait(), Ok(None)) {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            #[cfg(target_os = "linux")]
            Under::Terminal { term, .. } => {
                if super::procs::table()
                    .iter()
                    .any(|p| p.pid == self.pid && !p.zombie)
                {
                    let _ = super::procs::kill9(self.pid);
                }
                let _ = term.kill();
                let _ = term.wait();
            }
        }
        self.stdin = None;
    }
}

/// The environment the app runs with.
fn app_env(spec: &AppSpec) -> Vec<(String, String)> {
    let mut env = vec![
        (
            "IRIDIS_DATA_DIR".to_owned(),
            spec.data_dir().to_string_lossy().into_owned(),
        ),
        (
            "IRIDIS_JOURNEY_STATE".to_owned(),
            spec.state_path().to_string_lossy().into_owned(),
        ),
        ("GPUI_KIT_DRIVER".to_owned(), "stdin".to_owned()),
        ("GPUI_KIT_DRIVER_SIZE".to_owned(), "1440x900".to_owned()),
    ];
    env.extend(spec.env.iter().cloned());
    if let Some(d) = &spec.display {
        env.push(("DISPLAY".to_owned(), d.clone()));
    }
    env
}

/// The driver's replies, a line each, read on a thread of their own.
fn read_replies(out: impl std::io::Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { return };
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    rx
}

impl Drop for App {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A one-line summary of a probe snapshot for error messages.
pub fn summary(s: &Value) -> String {
    let st = &s["status"];
    format!(
        "root={} trusted={} aux={} focus={} active={} dirty={} tests={} expert={} notice={} run={} dialog={}",
        s["root"],
        s["trusted"],
        s["aux"],
        s["focus"],
        s["active"]["path"],
        s["active"]["dirty"],
        st["tests"]["text"],
        st["expert"],
        s["notices"]
            .as_array()
            .and_then(|n| n.last())
            .map_or(Value::Null, |n| n["text"].clone()),
        s["runtime"]["run"]["state"],
        s["dialog"],
    )
}

/// The active file's text in a snapshot.
pub fn active_text(s: &Value) -> &str {
    s["active"]["text"].as_str().unwrap_or("")
}

/// Whether a notice containing `needle` was shown (the probe keeps the last 32).
pub fn noticed(s: &Value, needle: &str) -> bool {
    s["notices"].as_array().is_some_and(|n| {
        n.iter()
            .any(|n| n["text"].as_str().is_some_and(|t| t.contains(needle)))
    })
}

/// The status bar's tests text.
pub fn tests_text(s: &Value) -> &str {
    s["status"]["tests"]["text"].as_str().unwrap_or("")
}
