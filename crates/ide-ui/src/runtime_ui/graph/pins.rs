//! Pinned positions per project (E-06; ADR 0725): where the user dragged nodes, as offsets
//! from their tidy places, keyed by the node's stable key (application and child IDs,
//! never a PID), so they survive restarts of the process and of the VM.
//!
//! Stored as JSON in `<data dir>/graph-layouts/<hash of the project root>.json`, with each
//! node's path for a reader (the key is what is matched). Written off the UI thread when a
//! drag ends or the layout is reset; a missing or unreadable file is an empty layout.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::model::key_of;
use super::scene::{Orientation, Pt};

const VERSION: u64 = 1;

/// The saved layout of one project.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// Offset per key, and the node's path when it was pinned.
    pub pins: HashMap<u64, (Pt, String)>,
    pub orientation: Orientation,
}

impl Layout {
    /// The offsets alone.
    pub fn offsets(&self) -> HashMap<u64, Pt> {
        self.pins.iter().map(|(k, (p, _))| (*k, *p)).collect()
    }
}

/// The file for project `root` under `data_dir`.
pub fn file_for(data_dir: &Path, root: &Path) -> PathBuf {
    let key = key_of(0, &[root.to_string_lossy().as_bytes()]);
    data_dir
        .join("graph-layouts")
        .join(format!("{key:016x}.json"))
}

/// Reads `path` (an empty layout if it is missing or not ours).
pub fn load(path: &Path) -> Layout {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Layout::default();
    };
    parse(&text).unwrap_or_default()
}

fn parse(text: &str) -> Option<Layout> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v.get("version")?.as_u64()? != VERSION {
        return None;
    }
    let mut out = Layout {
        orientation: match v.get("orientation").and_then(|o| o.as_str()) {
            Some("top-down") => Orientation::TopDown,
            _ => Orientation::LeftToRight,
        },
        ..Layout::default()
    };
    for p in v.get("pins")?.as_array()? {
        let key = u64::from_str_radix(p.get("key")?.as_str()?, 16).ok()?;
        let x = p.get("dx")?.as_f64()? as f32;
        let y = p.get("dy")?.as_f64()? as f32;
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        let path = p
            .get("path")
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_owned();
        out.pins.insert(key, (Pt { x, y }, path));
    }
    Some(out)
}

/// The file's text for `layout`.
pub fn to_json(layout: &Layout) -> String {
    let mut pins: Vec<_> = layout.pins.iter().collect();
    pins.sort_by_key(|(k, _)| **k);
    let pins: Vec<serde_json::Value> = pins
        .into_iter()
        .map(|(k, (p, path))| {
            serde_json::json!({
                "key": format!("{k:016x}"),
                "path": path,
                "dx": (p.x * 10.).round() / 10.,
                "dy": (p.y * 10.).round() / 10.,
            })
        })
        .collect();
    let v = serde_json::json!({
        "version": VERSION,
        "orientation": match layout.orientation {
            Orientation::LeftToRight => "left-to-right",
            Orientation::TopDown => "top-down",
        },
        "pins": pins,
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// Writes `layout` to `path` through the one safe writer (a crash leaves the old one; two
/// windows saving at once each use their own temporary file: VSC-15, ADR 1154).
pub fn save(path: &Path, layout: &Layout) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-pins");
    ide_write::write(path, to_json(layout).as_bytes(), &OPTS).map(drop)
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_layout_round_trips_and_bad_files_are_empty() {
        let dir = std::env::temp_dir().join(format!("iridis-pins-{}", std::process::id()));
        let path = file_for(&dir, Path::new("/projects/otp_lab"));
        assert_eq!(load(&path), Layout::default());
        let mut l = Layout {
            orientation: Orientation::TopDown,
            ..Layout::default()
        };
        l.pins.insert(
            0xdead_beef,
            (Pt { x: 12.5, y: -40. }, "otp_lab › OtpLab.Config".into()),
        );
        save(&path, &l).unwrap();
        assert_eq!(load(&path), l);
        std::fs::write(&path, "{\"version\": 9}").unwrap();
        assert_eq!(load(&path), Layout::default());
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(load(&path), Layout::default());
        let _ = std::fs::remove_dir_all(&dir);
        // Another project, another file.
        assert_ne!(path, file_for(&dir, Path::new("/projects/other")));
    }
}
