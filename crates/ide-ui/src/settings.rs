//! User settings that survive a restart (ADR 0274): "run stale tests on save" (D-04, T6),
//! "format on save" (C-07, ADR 0362) and "warm up on open" (C-08, ADR 0400), all opt-in,
//! off by default. Warm-up has a per-folder override (`warm.folder on|off <path>`).
//!
//! The file is `settings.txt` in the app-data directory, in the session file's style: a
//! header line, then `key value` lines. Unknown keys are kept as they are (a newer build's
//! settings survive an older one), a wrong header or a missing file gives the defaults, and
//! writes are atomic (temporary file, then rename). Nothing secret is ever stored here.

use std::path::Path;

const FILE: &str = "settings.txt";
const HEADER: &str = "iridis-settings 1";
const KEY_STALE: &str = "tests.stale_on_save";
const KEY_FORMAT: &str = "format.on_save";
const KEY_WARM: &str = "warm.on_open";
const KEY_WARM_TEST: &str = "warm.test_env";
const KEY_WARM_DEPS: &str = "warm.fetch_deps";
const KEY_WARM_FOLDER: &str = "warm.folder";

/// Warm-on-open (C-08): the user's default and the per-folder overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warm {
    /// Warm up trusted folders when they open. Off by default.
    pub on_open: bool,
    /// Also compile the test environment (`envs = ["dev", "test"]`).
    pub test_env: bool,
    /// Run `mix deps.get` first when dependencies are missing (on by default).
    pub fetch_deps: bool,
    /// Folders that override `on_open`: (folder, on).
    pub folders: Vec<(std::path::PathBuf, bool)>,
}

impl Default for Warm {
    fn default() -> Self {
        Self {
            on_open: false,
            test_env: false,
            fetch_deps: true,
            folders: Vec::new(),
        }
    }
}

impl Warm {
    /// The override for `folder`, if one is set.
    pub fn folder(&self, folder: &Path) -> Option<bool> {
        self.folders
            .iter()
            .find(|(p, _)| p == folder)
            .map(|(_, on)| *on)
    }

    /// Sets (`Some`) or clears (`None`) the override for `folder`.
    pub fn set_folder(&mut self, folder: &Path, on: Option<bool>) {
        self.folders.retain(|(p, _)| p != folder);
        if let Some(on) = on {
            self.folders.push((folder.to_owned(), on));
        }
    }

    /// What warm-on-open does in `folder`.
    pub fn effective(&self, folder: &Path) -> ide_mix::warm::WarmSettings {
        let mut envs = vec!["dev".to_owned()];
        if self.test_env {
            envs.push("test".to_owned());
        }
        ide_mix::warm::WarmSettings {
            enabled: self.folder(folder).unwrap_or(self.on_open),
            envs,
            fetch_deps: self.fetch_deps,
        }
    }
}

/// The settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// Run `mix test --stale` after saves (trusted folders only). Off by default.
    pub stale_on_save: bool,
    /// Format Elixir files before an explicit save (trusted folders only). Off by default.
    pub format_on_save: bool,
    /// Warm-on-open (C-08).
    pub warm: Warm,
    /// Lines this build does not know, kept verbatim.
    other: Vec<String>,
}

impl Settings {
    /// Parses the file's text (see the module docs).
    pub fn parse(text: &str) -> Settings {
        let mut lines = text.lines();
        if lines.next().map(str::trim_end) != Some(HEADER) {
            return Settings::default();
        }
        let mut s = Settings::default();
        for line in lines {
            let line = line.trim_end_matches(['\r', '\n']);
            match line.split_once(' ') {
                Some((KEY_STALE, v)) => s.stale_on_save = v.trim() == "on",
                Some((KEY_FORMAT, v)) => s.format_on_save = v.trim() == "on",
                Some((KEY_WARM, v)) => s.warm.on_open = v.trim() == "on",
                Some((KEY_WARM_TEST, v)) => s.warm.test_env = v.trim() == "on",
                Some((KEY_WARM_DEPS, v)) => s.warm.fetch_deps = v.trim() != "off",
                Some((KEY_WARM_FOLDER, v)) => match v.split_once(' ') {
                    Some((on @ ("on" | "off"), path)) if !path.is_empty() => {
                        let on = on == "on";
                        s.warm.set_folder(Path::new(path), Some(on));
                    }
                    _ => s.other.push(line.to_owned()),
                },
                _ if line.trim().is_empty() => {}
                _ => s.other.push(line.to_owned()),
            }
        }
        s
    }

    /// The file's text.
    pub fn to_text(&self) -> String {
        let mut out = String::from(HEADER);
        out.push('\n');
        out.push_str(KEY_STALE);
        out.push_str(if self.stale_on_save {
            " on\n"
        } else {
            " off\n"
        });
        out.push_str(KEY_FORMAT);
        out.push_str(if self.format_on_save {
            " on\n"
        } else {
            " off\n"
        });
        let on_off = |b: bool| if b { " on\n" } else { " off\n" };
        for (key, v) in [
            (KEY_WARM, self.warm.on_open),
            (KEY_WARM_TEST, self.warm.test_env),
            (KEY_WARM_DEPS, self.warm.fetch_deps),
        ] {
            out.push_str(key);
            out.push_str(on_off(v));
        }
        for (path, on) in &self.warm.folders {
            // A path with a line break cannot be stored in this format; it is not kept.
            let Some(p) = path.to_str().filter(|p| !p.contains(['\n', '\r'])) else {
                continue;
            };
            out.push_str(KEY_WARM_FOLDER);
            out.push_str(if *on { " on " } else { " off " });
            out.push_str(p);
            out.push('\n');
        }
        for l in &self.other {
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    /// Reads the settings (one small file). Missing or unreadable: the defaults.
    pub fn load() -> Settings {
        crate::paths::data_dir()
            .and_then(|d| std::fs::read_to_string(d.join(FILE)).ok())
            .map_or_else(Settings::default, |t| Settings::parse(&t))
    }

    /// Changes one setting in the file: reads it again, applies `f`, writes it atomically,
    /// one writer at a time, so two parts of the app that each keep a copy never undo each
    /// other's change. Blocking file I/O: call it off the UI thread.
    pub fn update(f: impl FnOnce(&mut Settings)) {
        static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = WRITER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut s = Settings::load();
        f(&mut s);
        s.save();
    }

    /// Writes the settings atomically. Blocking file I/O: call it off the UI thread.
    pub fn save(&self) {
        let Some(dir) = crate::paths::data_dir() else {
            return;
        };
        if let Err(e) = write_atomic(&dir, &self.to_text()) {
            log::warn!("could not save the settings: {e}");
        }
    }
}

fn write_atomic(dir: &Path, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join("settings.txt.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, dir.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn stale_is_off_by_default_and_round_trips() {
        assert!(!Settings::default().stale_on_save);
        assert!(!Settings::parse("").stale_on_save);
        assert!(!Settings::parse("other-header\ntests.stale_on_save on\n").stale_on_save);
        let on = Settings {
            stale_on_save: true,
            ..Settings::default()
        };
        let back = Settings::parse(&on.to_text());
        assert_eq!(back, on);
    }

    #[test]
    fn format_on_save_is_off_by_default_and_round_trips() {
        assert!(!Settings::default().format_on_save);
        let s = Settings::parse("iridis-settings 1\nformat.on_save on\n");
        assert!(s.format_on_save && !s.stale_on_save);
        assert_eq!(Settings::parse(&s.to_text()), s);
    }

    #[test]
    fn warm_is_off_by_default_and_round_trips() {
        let d = Settings::default();
        assert!(!d.warm.on_open && !d.warm.test_env && d.warm.fetch_deps);
        let w = d.warm.effective(std::path::Path::new("/p"));
        assert!(!w.enabled);
        assert_eq!(w, ide_mix::warm::WarmSettings::default());
        let mut s = Settings::parse(
            "iridis-settings 1\nwarm.on_open on\nwarm.test_env on\nwarm.fetch_deps off\n\
             warm.folder off /home/u/my project\nwarm.folder bogus\n",
        );
        assert!(s.warm.on_open && s.warm.test_env && !s.warm.fetch_deps);
        assert_eq!(
            s.warm.folder(std::path::Path::new("/home/u/my project")),
            Some(false)
        );
        assert!(
            s.to_text().contains("warm.folder bogus\n"),
            "unknown forms are kept"
        );
        let off = s.warm.effective(std::path::Path::new("/home/u/my project"));
        assert!(!off.enabled);
        let on = s.warm.effective(std::path::Path::new("/elsewhere"));
        assert!(on.enabled && on.envs == ["dev", "test"] && !on.fetch_deps);
        s.warm
            .set_folder(std::path::Path::new("/home/u/my project"), Some(true));
        s.warm.set_folder(std::path::Path::new("/x"), Some(false));
        s.warm.set_folder(std::path::Path::new("/x"), None);
        let back = Settings::parse(&s.to_text());
        assert_eq!(back, s);
        assert_eq!(back.warm.folders.len(), 1);
    }

    #[test]
    fn unknown_lines_survive() {
        let s = Settings::parse("iridis-settings 1\nfuture.key 3\ntests.stale_on_save on\n");
        assert!(s.stale_on_save);
        assert!(s.to_text().contains("future.key 3\n"));
    }
}
