//! The diagnostics bundle: the redacted files the user previews, and the zip made from
//! exactly those bytes (ADR 0631).

use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use crate::redact::{Counts, Redactor, Scope};

/// The most of one log file a bundle keeps: its last 4 MiB, cut at a line start.
pub const LOG_TAIL: u64 = 4 << 20;

/// One file of the bundle, as it will be written into the zip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The path inside the zip (`logs/iridis.log`).
    pub name: String,
    /// The bytes, already redacted.
    pub bytes: Vec<u8>,
    /// What it is, in a few words ("this run's log").
    pub about: String,
    /// What was redacted.
    pub counts: Counts,
    /// Set when only the end of a longer file is kept: the original size in bytes.
    pub cut_from: Option<u64>,
}

impl Entry {
    /// The text for the preview (the bytes are always UTF-8: every entry is text).
    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.bytes)
    }

    /// One line for the file list: size, what was redacted, a cut.
    pub fn detail(&self) -> String {
        let mut d = format!(
            "{} · {}",
            human_size(self.bytes.len() as u64),
            self.counts.summary()
        );
        if let Some(n) = self.cut_from {
            d.push_str(&format!(
                " · last {} of {}",
                human_size(LOG_TAIL),
                human_size(n)
            ));
        }
        d
    }
}

/// What an export collects. The UI fills it on its thread from what it has in memory
/// (cheap); [`collect`] reads the files and redacts, off the UI thread.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    /// `about.txt`: version, commit, build, uptime, startup marks, window and GPU.
    pub about: Vec<(String, String)>,
    /// `toolchain.txt`: the toolchain doctor's report, when a folder's toolchain is known.
    pub toolchain: Option<String>,
    /// `trace.json`: the perf trace recorded so far.
    pub trace_json: Option<Vec<u8>>,
    /// Log files: (name in the zip, path, what it is). Missing files are skipped.
    pub logs: Vec<(String, PathBuf, String)>,
    /// `logs/recent.log`: the in-memory log, for builds that log to stderr.
    pub recent_log: Option<String>,
    /// Settings files: (name in the zip, path, what it is). Missing files are skipped.
    pub settings: Vec<(String, PathBuf, String)>,
    /// Open project roots (redacted as `<project>`).
    pub projects: Vec<PathBuf>,
    /// When the export was asked for (Unix seconds, UTC).
    pub now_unix: i64,
}

/// A bundle ready to preview and save.
#[derive(Clone, Debug, Default)]
pub struct Bundle {
    /// The files, in the zip's order: `README.txt` first.
    pub entries: Vec<Entry>,
    /// When the export was asked for (Unix seconds, UTC).
    pub created_unix: i64,
}

impl Bundle {
    /// Everything redacted, over all files.
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for e in &self.entries {
            c.add(e.counts);
        }
        c
    }

    /// The uncompressed size of all files.
    pub fn size(&self) -> u64 {
        self.entries.iter().map(|e| e.bytes.len() as u64).sum()
    }

    /// The suggested file name: `iridis-diagnostics-20261219-1325.zip` (UTC).
    pub fn file_name(&self) -> String {
        let (y, mo, d, h, mi, _) = civil(self.created_unix);
        format!("iridis-diagnostics-{y:04}{mo:02}{d:02}-{h:02}{mi:02}.zip")
    }

    /// The zip: every entry deflated, in order, stamped with the export time.
    pub fn to_zip(&self) -> io::Result<Vec<u8>> {
        use zip::write::SimpleFileOptions;
        let (y, mo, d, h, mi, s) = civil(self.created_unix);
        let stamp = zip::DateTime::from_date_and_time(
            y.clamp(1980, 2107) as u16,
            mo as u8,
            d as u8,
            h as u8,
            mi as u8,
            s as u8,
        )
        .unwrap_or_default();
        let opts = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(stamp)
            .unix_permissions(0o644);
        let mut w = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for e in &self.entries {
            w.start_file(e.name.as_str(), opts)
                .map_err(io::Error::other)?;
            w.write_all(&e.bytes)?;
        }
        Ok(w.finish().map_err(io::Error::other)?.into_inner())
    }

    /// Writes the zip to `path` atomically (a temporary file beside it, then a rename).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = self.to_zip()?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".part");
        let tmp = PathBuf::from(tmp);
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

/// Reads the files, redacts every text and builds the bundle. Blocking file I/O: call it
/// off the UI thread.
pub fn collect(inputs: Inputs) -> Bundle {
    let red = Redactor::new(&Scope::current(&inputs.projects));
    let mut entries = Vec::new();
    let mut push = |name: &str, about: &str, text: &str, cut_from: Option<u64>| {
        let r = red.redact(text);
        entries.push(Entry {
            name: name.to_owned(),
            bytes: r.text.into_bytes(),
            about: about.to_owned(),
            counts: r.counts,
            cut_from,
        });
    };
    push(
        "about.txt",
        "Iridis version, commit, build, window and GPU",
        &lines(&inputs.about),
        None,
    );
    let system: Vec<(String, String)> = crate::system::facts()
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
    push(
        "system.txt",
        "operating system, CPU, memory, session",
        &lines(&system),
        None,
    );
    if let Some(t) = &inputs.toolchain {
        push("toolchain.txt", "the toolchain doctor's report", t, None);
    }
    if let Some(j) = &inputs.trace_json {
        push(
            "trace.json",
            "startup and recent performance markers (opens in ui.perfetto.dev)",
            &String::from_utf8_lossy(j),
            None,
        );
    }
    for (name, path, about) in &inputs.logs {
        if let Ok(Some((text, cut))) = read_tail(path, LOG_TAIL) {
            push(name, about, &text, cut);
        }
    }
    if let Some(t) = &inputs.recent_log {
        push(
            "logs/recent.log",
            "this run's log lines kept in memory",
            t,
            None,
        );
    }
    for (name, path, about) in &inputs.settings {
        if let Ok(text) = std::fs::read_to_string(path) {
            push(name, about, &text, None);
        }
    }
    let readme = readme(&entries);
    entries.insert(
        0,
        Entry {
            name: "README.txt".to_owned(),
            bytes: readme.into_bytes(),
            about: "what this archive holds and what was removed".to_owned(),
            counts: Counts::default(),
            cut_from: None,
        },
    );
    Bundle {
        entries,
        created_unix: inputs.now_unix,
    }
}

fn lines(kv: &[(String, String)]) -> String {
    let w = kv.iter().map(|(k, _)| k.chars().count()).max().unwrap_or(0);
    let mut s = String::new();
    for (k, v) in kv {
        s.push_str(&format!("{k:<w$}  {v}\n"));
    }
    s
}

/// The archive's `README.txt`.
fn readme(entries: &[Entry]) -> String {
    let mut s = String::from(
        "Iridis diagnostics\n\
         ==================\n\n\
         Iridis made this archive when you chose Help > Export Diagnostics. It was shown to\n\
         you file by file before it was saved, and Iridis never uploads it. Attach it to an\n\
         issue yourself if you want to share it.\n\n\
         Files\n-----\n",
    );
    let w = entries
        .iter()
        .map(|e| e.name.chars().count())
        .max()
        .unwrap_or(0)
        .max("README.txt".len());
    s.push_str(&format!("{:<w$}  {}\n", "README.txt", "this file"));
    for e in entries {
        s.push_str(&format!(
            "{:<w$}  {} ({})\n",
            e.name,
            e.about,
            e.counts.summary()
        ));
    }
    s.push_str(
        "\nRemoved before saving\n---------------------\n\
         - Secrets become <redacted>: private keys, API tokens (GitHub, GitLab, AWS, Slack,\n\
         \x20 Stripe, Google, Hex, npm, JWTs), Authorization headers, passwords in URLs, secret\n\
         \x20 query parameters, the Erlang cookie, and any value whose key names a secret\n\
         \x20 (password, secret, token, api_key, cookie, salt, auth ...).\n\
         - E-mail addresses become <email>.\n\
         - The open project's folder becomes <project>; your home folder becomes ~; other\n\
         \x20 users' home folders become /home/<user>.\n\
         - Your user name and this computer's name become <user> and <host>.\n\n\
         Kept: Iridis and OS versions, module and file names inside the project, timings,\n\
         loopback addresses and ports. Log files keep their last 4 MiB.\n",
    );
    s
}

/// The end of the file at `path`, at most `max` bytes, starting at a line: the text and, if
/// it was cut, the file's full size. `Ok(None)` if there is no such file.
pub fn read_tail(path: &Path, max: u64) -> io::Result<Option<(String, Option<u64>)>> {
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let len = f.metadata()?.len();
    let cut = len > max;
    if cut {
        f.seek(SeekFrom::Start(len - max))?;
    }
    let mut buf = Vec::with_capacity(len.min(max) as usize);
    f.take(max).read_to_end(&mut buf)?;
    let start = if cut {
        buf.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1)
    } else {
        0
    };
    Ok(Some((
        String::from_utf8_lossy(&buf[start..]).into_owned(),
        cut.then_some(len),
    )))
}

/// "12 KB", "3.4 MB".
pub fn human_size(n: u64) -> String {
    match n {
        0..1000 => format!("{n} B"),
        1000..1_000_000 => format!("{:.0} KB", n as f64 / 1e3),
        _ => format!("{:.1} MB", n as f64 / 1e6),
    }
}

/// UTC civil time of `unix` seconds: (year, month, day, hour, minute, second).
fn civil(unix: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    // Howard Hinnant's days_from_civil inverse.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m,
        d,
        (secs / 3600) as u32,
        (secs / 60 % 60) as u32,
        (secs % 60) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ide-diag-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn civil_time() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        // 2026-12-19 13:25:07 UTC.
        assert_eq!(civil(1_797_686_707), (2026, 12, 19, 13, 25, 7));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0));
    }

    #[test]
    fn tail_starts_at_a_line_and_reports_the_cut() {
        let d = tmp("tail");
        let p = d.join("a.log");
        std::fs::write(&p, "one\ntwo\nthree\n").unwrap();
        assert_eq!(
            read_tail(&p, 100).unwrap(),
            Some(("one\ntwo\nthree\n".into(), None))
        );
        // The last 8 bytes are "o\nthree\n": the partial line is dropped.
        assert_eq!(
            read_tail(&p, 8).unwrap(),
            Some(("three\n".into(), Some(14)))
        );
        assert_eq!(read_tail(&d.join("missing"), 8).unwrap(), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn collect_redacts_every_file_and_the_zip_holds_exactly_the_preview() {
        let d = tmp("collect");
        let log = d.join("iridis.log");
        let home = std::env::var("HOME").unwrap_or_default();
        std::fs::write(
            &log,
            format!(
                "[1.0ms INFO iridis] opened {}/proj\nSECRET_KEY_BASE=abc\n",
                d.display()
            ),
        )
        .unwrap();
        let settings = d.join("settings.txt");
        std::fs::write(
            &settings,
            "iridis-settings 1\nui.theme dark\napi_token = t0k3n\n",
        )
        .unwrap();
        let inputs = Inputs {
            about: vec![("Version".into(), "0.0.1".into())],
            toolchain: Some(format!("elixir at {home}/.local/bin/elixir\n")),
            trace_json: Some(br#"{"traceEvents":[]}"#.to_vec()),
            logs: vec![
                (
                    "logs/iridis.log".into(),
                    log.clone(),
                    "this run's log".into(),
                ),
                (
                    "logs/iridis.previous.log".into(),
                    d.join("none.log"),
                    "previous".into(),
                ),
            ],
            recent_log: None,
            settings: vec![("settings.txt".into(), settings, "settings".into())],
            projects: vec![d.join("proj")],
            now_unix: 1_797_686_707,
        };
        let b = collect(inputs);
        let names: Vec<&str> = b.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "README.txt",
                "about.txt",
                "system.txt",
                "toolchain.txt",
                "trace.json",
                "logs/iridis.log",
                "settings.txt"
            ]
        );
        let text = |n: &str| {
            b.entries
                .iter()
                .find(|e| e.name == n)
                .map(|e| e.text().into_owned())
                .unwrap()
        };
        assert!(
            text("logs/iridis.log").contains("opened <project>"),
            "{}",
            text("logs/iridis.log")
        );
        assert!(text("logs/iridis.log").contains("SECRET_KEY_BASE=<redacted>"));
        assert!(text("settings.txt").contains("api_token = <redacted>"));
        if !home.is_empty() {
            assert!(
                text("toolchain.txt").starts_with("elixir at ~/.local"),
                "{}",
                text("toolchain.txt")
            );
        }
        assert!(text("README.txt").contains("never uploads"));
        assert!(b.counts().secrets >= 2);
        assert_eq!(b.file_name(), "iridis-diagnostics-20261219-1325.zip");

        // The zip holds the same files with the same bytes, in the same order.
        let zip = b.to_zip().unwrap();
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
        assert_eq!(a.len(), b.entries.len());
        for (i, e) in b.entries.iter().enumerate() {
            let mut f = a.by_index(i).unwrap();
            assert_eq!(f.name().unwrap(), e.name);
            let mut got = Vec::new();
            f.read_to_end(&mut got).unwrap();
            assert_eq!(got, e.bytes, "{}", e.name);
        }
        // Saved atomically, no partial file left.
        let out = d.join(b.file_name());
        b.save(&out).unwrap();
        assert!(out.exists());
        assert!(!d.join(format!("{}.part", b.file_name())).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(12_345), "12 KB");
        assert_eq!(human_size(3_400_000), "3.4 MB");
    }
}
