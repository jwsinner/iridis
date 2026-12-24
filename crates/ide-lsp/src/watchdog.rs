//! Notices a server that is alive but stuck or looping (EXP-03, ADR 1082): its process never
//! exits, so the crash restart policy never fires, while its progress spins forever, its
//! answers stop or a core stays busy.
//!
//! The session thread feeds it what it sees (progress, answers, timeouts, the client's own
//! edits, the server tree's CPU time) and asks it every [`WatchdogPolicy::check_every`]. It
//! decides; the session only reports ([`crate::Event::Stuck`], [`crate::Event::Unstuck`]).
//! Nothing here restarts anything: the user does, from the status bar.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// When a running server counts as stuck (see [`crate::SessionConfig::watchdog`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WatchdogPolicy {
    /// How often the session checks.
    pub check_every: Duration,
    /// Work in progress with no begin, report or end for this long.
    pub progress_quiet: Duration,
    /// This many requests in a row timed out with no answer in between.
    pub timeouts: u32,
    /// The same work began this many times within [`WatchdogPolicy::loop_window`] with no
    /// edit or save from the client.
    pub loop_begins: u32,
    /// See [`WatchdogPolicy::loop_begins`].
    pub loop_window: Duration,
    /// The server's processes used at least [`WatchdogPolicy::busy_share`] of one core for
    /// this long, with nothing in progress, no request waiting and no edit or save from the
    /// client. Only where the CPU time is known (Linux).
    pub busy_for: Duration,
    /// See [`WatchdogPolicy::busy_for`]: 0.9 is 90 % of one core.
    pub busy_share: f64,
}

impl Default for WatchdogPolicy {
    fn default() -> Self {
        Self {
            check_every: Duration::from_secs(10),
            progress_quiet: Duration::from_secs(10 * 60),
            timeouts: 3,
            loop_begins: 6,
            loop_window: Duration::from_secs(120),
            busy_for: Duration::from_secs(180),
            busy_share: 0.9,
        }
    }
}

/// What the watchdog has seen of one server process.
pub(crate) struct Watch {
    policy: WatchdogPolicy,
    pub next_check: Instant,
    /// Open work: token → (title, last begin/report).
    progress: HashMap<String, (String, Instant)>,
    /// Recent begins: (when, title).
    begins: VecDeque<(Instant, String)>,
    timeouts: u32,
    /// The client's last change or save (or the server's start).
    last_edit: Instant,
    /// (when, the server tree's CPU time).
    cpu: VecDeque<(Instant, Duration)>,
    /// The reason reported, while stuck.
    pub reported: Option<String>,
}

fn mins(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 120 {
        format!("{} min", s / 60)
    } else {
        format!("{s} s")
    }
}

impl Watch {
    pub fn new(policy: WatchdogPolicy, now: Instant) -> Self {
        Self {
            policy,
            next_check: now + policy.check_every,
            progress: HashMap::new(),
            begins: VecDeque::new(),
            timeouts: 0,
            last_edit: now,
            cpu: VecDeque::new(),
            reported: None,
        }
    }

    pub fn progress_begin(&mut self, token: &str, title: &str, now: Instant) {
        self.progress
            .insert(token.to_owned(), (title.to_owned(), now));
        self.begins.push_back((now, title.to_owned()));
        while self.begins.len() > 64 {
            self.begins.pop_front();
        }
    }

    pub fn progress_report(&mut self, token: &str, now: Instant) {
        if let Some(p) = self.progress.get_mut(token) {
            p.1 = now;
        }
    }

    pub fn progress_end(&mut self, token: &str) {
        self.progress.remove(token);
    }

    pub fn answered(&mut self) {
        self.timeouts = 0;
    }

    pub fn timed_out(&mut self) {
        self.timeouts += 1;
    }

    pub fn edited(&mut self, now: Instant) {
        self.last_edit = now;
    }

    /// Records a CPU-time sample of the server's processes.
    pub fn cpu_sample(&mut self, now: Instant, total: Duration) {
        self.cpu.push_back((now, total));
        let keep = self.policy.busy_for + self.policy.check_every * 2;
        while self
            .cpu
            .front()
            .is_some_and(|(t, _)| now.saturating_duration_since(*t) > keep)
        {
            self.cpu.pop_front();
        }
    }

    /// Why the server looks stuck now, if it does. `requests_waiting`: requests in flight.
    pub fn verdict(&self, now: Instant, requests_waiting: bool) -> Option<String> {
        let p = &self.policy;
        if self.timeouts >= p.timeouts {
            return Some(format!(
                "it did not answer the last {} requests",
                self.timeouts
            ));
        }
        if let Some((title, at)) = self
            .progress
            .values()
            .filter(|(_, at)| now.saturating_duration_since(*at) >= p.progress_quiet)
            .min_by_key(|(_, at)| *at)
        {
            return Some(format!(
                "“{title}” has shown no progress for {}",
                mins(now.saturating_duration_since(*at))
            ));
        }
        let since = self
            .last_edit
            .max(now.checked_sub(p.loop_window).unwrap_or(self.last_edit));
        let mut counts: HashMap<&str, u32> = HashMap::new();
        for (_, title) in self.begins.iter().filter(|(t, _)| *t >= since) {
            *counts.entry(title.as_str()).or_default() += 1;
        }
        if let Some((title, n)) = counts
            .into_iter()
            .filter(|(_, n)| *n >= p.loop_begins)
            .max_by_key(|(_, n)| *n)
        {
            return Some(format!(
                "it started “{title}” {n} times in {} with no edit",
                mins(p.loop_window)
            ));
        }
        let quiet = self.progress.is_empty()
            && !requests_waiting
            && now.saturating_duration_since(self.last_edit) >= p.busy_for;
        if quiet && let (Some((t0, c0)), Some((t1, c1))) = (self.cpu.front(), self.cpu.back()) {
            let wall = t1.saturating_duration_since(*t0);
            if wall >= p.busy_for {
                let share = c1.saturating_sub(*c0).as_secs_f64() / wall.as_secs_f64();
                if share >= p.busy_share {
                    return Some(format!(
                        "it has kept {:.0} % of a core busy for {} with nothing in progress",
                        share * 100.0,
                        mins(wall)
                    ));
                }
            }
        }
        None
    }
}

/// CPU time (user + system, with their reaped children's) of the processes `pids`, from
/// `/proc` (Linux); `None` elsewhere or when nothing could be read.
pub(crate) fn cpu_time(pids: &[u32]) -> Option<Duration> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    // USER_HZ: 100 on every Linux architecture Iridis builds for.
    const TICK: f64 = 0.01;
    let mut ticks: u64 = 0;
    let mut any = false;
    for pid in pids {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        if let Some(t) = stat_ticks(&stat) {
            ticks += t;
            any = true;
        }
    }
    any.then(|| Duration::from_secs_f64(ticks as f64 * TICK))
}

/// The CPU ticks in one `/proc/<pid>/stat` line: the process's own (`utime`, `stime`) and
/// those of its children it has reaped (`cutime`, `cstime`), so a worker that ended between
/// two samples stays in the sum through its parent (ADR 1281).
fn stat_ticks(stat: &str) -> Option<u64> {
    // After the command name (which may hold spaces), fields 3.. follow.
    let rest = stat.rfind(')').map(|i| &stat[i + 1..])?;
    let f: Vec<&str> = rest.split_ascii_whitespace().collect();
    // utime and stime are fields 14 and 15 overall: 12 and 13 after the name.
    let u = f.get(11)?.parse::<u64>().ok()?;
    let s = f.get(12)?.parse::<u64>().ok()?;
    // cutime and cstime (16 and 17) are signed; a kernel without them gives none.
    let child = |i: usize| {
        f.get(i)
            .and_then(|v| v.parse::<i64>().ok())
            .map_or(0, |t| t.max(0) as u64)
    };
    Some(u + s + child(13) + child(14))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> WatchdogPolicy {
        WatchdogPolicy {
            check_every: Duration::from_secs(1),
            progress_quiet: Duration::from_secs(60),
            timeouts: 3,
            loop_begins: 4,
            loop_window: Duration::from_secs(60),
            busy_for: Duration::from_secs(30),
            busy_share: 0.9,
        }
    }

    #[test]
    fn quiet_progress_timeouts_loops_and_busy_cpu() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut w = Watch::new(policy(), t0);
        assert_eq!(w.verdict(t0, false), None);

        // Progress with no report for a minute; a report clears it.
        w.progress_begin("1", "Building app", at(0));
        assert_eq!(w.verdict(at(59), false), None);
        assert!(w.verdict(at(61), false).unwrap().contains("Building app"));
        w.progress_report("1", at(61));
        assert_eq!(w.verdict(at(62), false), None);
        w.progress_end("1");

        // Three timeouts in a row; an answer resets the count.
        for _ in 0..3 {
            w.timed_out();
        }
        assert!(w.verdict(at(62), true).unwrap().contains("did not answer"));
        w.answered();
        assert_eq!(w.verdict(at(62), false), None);

        // The same build begun 4 times in a minute without an edit; an edit forgives it.
        for s in [70, 75, 80, 85] {
            w.progress_begin(&s.to_string(), "Building app", at(s));
            w.progress_end(&s.to_string());
        }
        assert!(w.verdict(at(86), false).unwrap().contains("4 times"));
        w.edited(at(86));
        assert_eq!(w.verdict(at(87), false), None);

        // A busy core with nothing in progress; not while work is in progress or a
        // request waits.
        let mut w = Watch::new(policy(), t0);
        for s in 0..=31 {
            w.cpu_sample(at(s), Duration::from_secs(s));
        }
        assert!(w.verdict(at(31), false).unwrap().contains("% of a core"));
        assert_eq!(w.verdict(at(31), true), None);
        w.progress_begin("x", "Indexing", at(31));
        assert_eq!(w.verdict(at(31), false), None);
        // Mostly idle: no verdict.
        let mut w = Watch::new(policy(), t0);
        for s in 0..=31 {
            w.cpu_sample(at(s), Duration::from_millis(s * 100));
        }
        assert_eq!(w.verdict(at(31), false), None);
    }

    /// ADR 1281: a process's CPU time counts the children it has reaped (`cutime`,
    /// `cstime`), so a worker that ended between two samples still counts.
    #[test]
    fn stat_ticks_count_reaped_children() {
        // pid (comm with ") " in it) state ppid … utime stime cutime cstime …
        let stat = "4242 (beam.smp) x) S 1 4242 4242 0 -1 4194560 100 0 0 0 \
                    250 50 1200 300 20 0 30 0 123456 0 0";
        assert_eq!(stat_ticks(stat), Some(250 + 50 + 1200 + 300));
        // A negative child time (a signed field) counts as none.
        let stat = "7 (sh) S 1 7 7 0 -1 0 0 0 0 0 5 6 -1 -1 20 0 1 0 1 0 0";
        assert_eq!(stat_ticks(stat), Some(11));
        assert_eq!(stat_ticks("7 (sh) S 1 7"), None);
        assert_eq!(stat_ticks("garbage"), None);
    }

    #[test]
    fn cpu_time_of_this_process() {
        if !cfg!(target_os = "linux") {
            assert_eq!(cpu_time(&[std::process::id()]), None);
            return;
        }
        let start = Instant::now();
        let mut x = 0u64;
        while start.elapsed() < Duration::from_millis(150) {
            x = x.wrapping_mul(31).wrapping_add(7);
        }
        std::hint::black_box(x);
        let t = cpu_time(&[std::process::id()]).unwrap();
        assert!(t >= Duration::from_millis(50), "{t:?}");
        assert_eq!(cpu_time(&[u32::MAX]), None);
    }
}
