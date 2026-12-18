//! When to re-run the project probe (spec MX-01, §8.4: on `mix.exs`, `mix.lock` or config
//! change) and a small debouncer for the caller's file-watcher loop (ADR 0134).
//!
//! [`trigger`] is pure path arithmetic (no I/O, no allocation beyond the result): feed it
//! every changed path the watcher reports. [`Debouncer`] coalesces bursts (an editor's
//! write-and-rename, `mix deps.get` rewriting the lock) and never runs two probes at once;
//! it takes the clock as an argument so it is testable and owns no thread.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::ProjectModel;

/// Default quiet period: no relevant change for this long before a probe starts.
pub const DEFAULT_QUIET: Duration = Duration::from_millis(250);

/// Why a change needs a new probe (or a new toolchain resolution, which then re-probes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// The root's or an app's `mix.exs` changed, appeared or disappeared (also a new
    /// umbrella child).
    MixExs(PathBuf),
    /// The lock file changed.
    MixLock,
    /// A file under the config directory changed.
    Config(PathBuf),
    /// An app directory itself was removed or renamed.
    AppDir(PathBuf),
    /// A toolchain declaration (`.tool-versions`, `mise.toml`, `.mise.toml`) at the root
    /// changed: resolve the toolchain again, then probe.
    Toolchain(PathBuf),
}

/// Whether a change to `path` (absolute, as the watcher reports it) needs a re-probe of
/// `model`. Paths under `_build` and `deps` never do.
pub fn trigger(model: &ProjectModel, path: &Path) -> Option<Trigger> {
    let rel = path.strip_prefix(&model.root).ok()?;
    let mut comps = rel.components().map(|c| c.as_os_str());
    let first = comps.next()?;
    if first == "_build" || first == "deps" {
        return None;
    }
    let lockfile = model.probe.as_ref().map(|p| p.lockfile.as_path());
    let config_dir = model
        .probe
        .as_ref()
        .and_then(|p| p.config_path.parent())
        .map_or_else(|| model.root.join("config"), Path::to_owned);
    if rel.as_os_str() == "mix.exs" {
        return Some(Trigger::MixExs(path.to_owned()));
    }
    if lockfile.map_or(rel.as_os_str() == "mix.lock", |l| l == path) {
        return Some(Trigger::MixLock);
    }
    if path.starts_with(&config_dir) && path != config_dir {
        return Some(Trigger::Config(path.to_owned()));
    }
    if matches!(
        rel.to_str(),
        Some(".tool-versions" | "mise.toml" | ".mise.toml")
    ) {
        return Some(Trigger::Toolchain(path.to_owned()));
    }
    for app in &model.apps {
        if app.dir != model.root && path == app.dir.join("mix.exs") {
            return Some(Trigger::MixExs(path.to_owned()));
        }
        if app.dir != model.root && path == app.dir {
            return Some(Trigger::AppDir(path.to_owned()));
        }
    }
    // A new umbrella child: <apps_path>/<name>/mix.exs.
    if let Some(apps) = &model.apps_path {
        let apps_dir = model.root.join(apps);
        if let Ok(r) = path.strip_prefix(&apps_dir) {
            let mut c = r.components();
            if let (Some(_), Some(f), None) = (c.next(), c.next(), c.next())
                && f.as_os_str() == "mix.exs"
            {
                return Some(Trigger::MixExs(path.to_owned()));
            }
        }
    }
    None
}

/// The first trigger among `paths`, if any.
pub fn first_trigger<'a>(
    model: &ProjectModel,
    paths: impl IntoIterator<Item = &'a Path>,
) -> Option<Trigger> {
    paths.into_iter().find_map(|p| trigger(model, p))
}

/// Coalesces triggers into probe runs: a run starts after [`DEFAULT_QUIET`] (or the
/// configured quiet period) without new triggers, at most one runs at a time, and a trigger
/// during a run schedules exactly one more run after it.
///
/// Use: call [`note`](Self::note) for each trigger, wake at [`deadline`](Self::deadline)
/// and call [`poll`](Self::poll); when it returns true, start the probe and call
/// [`finished`](Self::finished) when it ends.
#[derive(Clone, Debug)]
pub struct Debouncer {
    quiet: Duration,
    last: Option<Instant>,
    running: bool,
}

impl Default for Debouncer {
    fn default() -> Self {
        Self::new(DEFAULT_QUIET)
    }
}

impl Debouncer {
    /// A debouncer with the given quiet period.
    pub fn new(quiet: Duration) -> Self {
        Self {
            quiet,
            last: None,
            running: false,
        }
    }

    /// Records a trigger at `now`.
    pub fn note(&mut self, now: Instant) {
        self.last = Some(now);
    }

    /// When to call [`poll`](Self::poll) next, if a run is pending.
    pub fn deadline(&self) -> Option<Instant> {
        if self.running {
            return None;
        }
        self.last.map(|t| t + self.quiet)
    }

    /// True if a run should start now (then the debouncer considers it running).
    pub fn poll(&mut self, now: Instant) -> bool {
        match self.deadline() {
            Some(d) if now >= d => {
                self.last = None;
                self.running = true;
                true
            }
            _ => false,
        }
    }

    /// The run ended. A trigger noted while it ran makes the next [`poll`](Self::poll) due
    /// after the quiet period counted from that trigger.
    pub fn finished(&mut self) {
        self.running = false;
    }

    /// True while a run is in progress.
    pub fn is_running(&self) -> bool {
        self.running
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{App, Origin};

    fn app(dir: &Path) -> App {
        App {
            name: "a".into(),
            name_declared: true,
            dir: dir.to_owned(),
            version: None,
            source_paths: vec!["lib".into()],
            erlang_paths: vec![],
            test_paths: vec!["test".into()],
            paths_exact: true,
            deps: vec![],
            deps_exact: true,
        }
    }

    fn umbrella() -> ProjectModel {
        let root = PathBuf::from("/p");
        ProjectModel {
            apps: vec![app(&root.join("apps/a")), app(&root.join("apps/b"))],
            root,
            origin: Origin::Provisional,
            umbrella: true,
            apps_path: Some("apps".into()),
            probe: None,
        }
    }

    #[test]
    fn triggers() {
        let m = umbrella();
        let t = |p: &str| trigger(&m, Path::new(p));
        assert!(matches!(t("/p/mix.exs"), Some(Trigger::MixExs(_))));
        assert_eq!(t("/p/mix.lock"), Some(Trigger::MixLock));
        assert!(matches!(t("/p/config/dev.exs"), Some(Trigger::Config(_))));
        assert!(matches!(t("/p/config/sub/x.exs"), Some(Trigger::Config(_))));
        assert!(matches!(t("/p/apps/a/mix.exs"), Some(Trigger::MixExs(_))));
        assert!(matches!(t("/p/apps/new/mix.exs"), Some(Trigger::MixExs(_))));
        assert!(matches!(t("/p/apps/b"), Some(Trigger::AppDir(_))));
        assert!(matches!(
            t("/p/.tool-versions"),
            Some(Trigger::Toolchain(_))
        ));
        for none in [
            "/p/lib/a.ex",
            "/p/apps/a/lib/mix.exs",
            "/p/apps/a/test/a_test.exs",
            "/p/deps/x/mix.exs",
            "/p/_build/dev/lib/x/mix.exs",
            "/p/config",
            "/q/mix.exs",
            "/p/apps/a/config/x.exs",
            "/p/sub/.tool-versions",
        ] {
            assert_eq!(t(none), None, "{none}");
        }
        assert!(first_trigger(&m, [Path::new("/p/lib/x.ex"), Path::new("/p/mix.lock")]).is_some());
    }

    #[test]
    fn probed_lock_and_config_paths() {
        let mut m = umbrella();
        m.probe = Some(crate::project::ProbeFacts {
            schema: 1,
            mix_env: "dev".into(),
            elixir: "1.20.5".into(),
            otp: "29".into(),
            project_module: "U".into(),
            build_path: "/p/_build/dev".into(),
            deps_path: "/p/deps".into(),
            lockfile: "/p/locks/my.lock".into(),
            config_path: "/p/settings/config.exs".into(),
            environments: vec![],
            preferred_envs: vec![],
            root_deps: vec![],
            warnings: vec![],
            elapsed: Duration::ZERO,
            eval: Duration::ZERO,
            beam_cached: false,
        });
        let t = |p: &str| trigger(&m, Path::new(p));
        assert_eq!(t("/p/locks/my.lock"), Some(Trigger::MixLock));
        assert_eq!(t("/p/mix.lock"), None);
        assert!(matches!(
            t("/p/settings/prod.exs"),
            Some(Trigger::Config(_))
        ));
        assert_eq!(t("/p/config/dev.exs"), None);
    }

    #[test]
    fn debounces_and_serializes() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut d = Debouncer::new(ms(100));
        assert!(!d.poll(t0));
        d.note(t0);
        d.note(t0 + ms(50)); // burst extends the quiet period
        assert_eq!(d.deadline(), Some(t0 + ms(150)));
        assert!(!d.poll(t0 + ms(120)));
        assert!(d.poll(t0 + ms(150)));
        assert!(d.is_running());
        // A trigger during the run: no second concurrent run, one run after it.
        d.note(t0 + ms(200));
        assert!(!d.poll(t0 + ms(400)));
        d.finished();
        assert!(d.poll(t0 + ms(400)));
        d.finished();
        assert!(!d.poll(t0 + ms(1000)));
    }
}
