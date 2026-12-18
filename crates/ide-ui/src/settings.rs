//! User settings that survive a restart (ADR 0274): "run stale tests on save" (D-04, T6)
//! and "format on save" (C-07, ADR 0362), both opt-in, off by default.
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

/// The settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// Run `mix test --stale` after saves (trusted folders only). Off by default.
    pub stale_on_save: bool,
    /// Format Elixir files before an explicit save (trusted folders only). Off by default.
    pub format_on_save: bool,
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
    fn unknown_lines_survive() {
        let s = Settings::parse("iridis-settings 1\nfuture.key 3\ntests.stale_on_save on\n");
        assert!(s.stale_on_save);
        assert!(s.to_text().contains("future.key 3\n"));
    }
}
