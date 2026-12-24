//! A small, reproducible `.tar.gz` writer for the Linux package (ADR 1211): POSIX ustar
//! entries with fixed owner (0/0, no names), one modification time, the given modes, and a
//! directory entry before each folder's files. Plus a reader, to check what was written.

use std::collections::BTreeSet;
use std::io::{Read as _, Write as _};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

/// One entry: `/`-separated path, contents, permission bits. Directories end in `/` and
/// have no contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Path inside the archive.
    pub path: String,
    /// File contents (empty for a directory).
    pub data: Vec<u8>,
    /// Permission bits.
    pub mode: u32,
}

fn octal(field: &mut [u8], value: u64) -> Result<(), String> {
    let digits = field.len() - 1;
    let s = format!("{value:0digits$o}");
    if s.len() > digits {
        return Err(format!("{value} does not fit a {digits}-digit tar field"));
    }
    field[..digits].copy_from_slice(s.as_bytes());
    field[digits] = 0;
    Ok(())
}

/// Splits `path` into ustar's `prefix` (≤ 155 bytes) and `name` (≤ 100 bytes).
fn split_name(path: &str) -> Result<(&str, &str), String> {
    if path.len() <= 100 {
        return Ok(("", path));
    }
    let bytes = path.as_bytes();
    for (i, &c) in bytes.iter().enumerate() {
        if c == b'/' && i <= 155 && path.len() - i - 1 <= 100 && i > 0 {
            return Ok((&path[..i], &path[i + 1..]));
        }
    }
    Err(format!("path too long for a tar entry: {path}"))
}

fn header(item: &Item, mtime: i64) -> Result<[u8; 512], String> {
    let mut h = [0u8; 512];
    let is_dir = item.path.ends_with('/');
    let (prefix, name) = split_name(&item.path)?;
    h[..name.len()].copy_from_slice(name.as_bytes());
    octal(&mut h[100..108], u64::from(item.mode & 0o7777))?;
    octal(&mut h[108..116], 0)?;
    octal(&mut h[116..124], 0)?;
    octal(
        &mut h[124..136],
        if is_dir { 0 } else { item.data.len() as u64 },
    )?;
    octal(&mut h[136..148], u64::try_from(mtime.max(0)).unwrap_or(0))?;
    h[148..156].copy_from_slice(b"        ");
    h[156] = if is_dir { b'5' } else { b'0' };
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    octal(&mut h[148..155], u64::from(sum))?;
    h[155] = b' ';
    Ok(h)
}

/// The items with a `dir/` entry (mode 0755) before the first file in each folder.
pub fn with_dirs(files: &[Item]) -> Vec<Item> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for f in files {
        let parts: Vec<&str> = f.path.trim_end_matches('/').split('/').collect();
        for i in 1..parts.len() {
            let dir = format!("{}/", parts[..i].join("/"));
            if seen.insert(dir.clone()) {
                out.push(Item {
                    path: dir,
                    data: Vec::new(),
                    mode: 0o755,
                });
            }
        }
        if f.path.ends_with('/') {
            if seen.insert(f.path.clone()) {
                out.push(f.clone());
            }
        } else {
            out.push(f.clone());
        }
    }
    out
}

/// The uncompressed archive.
pub fn build(items: &[Item], mtime: i64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for item in items {
        if item.path.starts_with('/')
            || item
                .path
                .trim_end_matches('/')
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
        {
            return Err(format!("bad archive path {:?}", item.path));
        }
        out.extend_from_slice(&header(item, mtime)?);
        if !item.path.ends_with('/') {
            out.extend_from_slice(&item.data);
            out.resize(out.len().div_ceil(512) * 512, 0);
        }
    }
    out.resize(out.len() + 1024, 0);
    Ok(out)
}

/// `build`, gzip-compressed (no file name or time in the gzip header).
pub fn build_gz(items: &[Item], mtime: i64) -> Result<Vec<u8>, String> {
    let raw = build(items, mtime)?;
    let mut gz = GzEncoder::new(Vec::new(), Compression::new(6));
    gz.write_all(&raw).map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())
}

fn parse_octal(field: &[u8]) -> Result<u64, String> {
    let s: String = field
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as char)
        .collect();
    let s = s.trim();
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(s, 8).map_err(|e| format!("bad octal field {s:?}: {e}"))
}

/// Reads a ustar archive (`.tar`, or `.tar.gz` if it starts with the gzip magic).
pub fn read(bytes: &[u8]) -> Result<Vec<Item>, String> {
    let raw;
    let b = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut v = Vec::new();
        GzDecoder::new(bytes)
            .read_to_end(&mut v)
            .map_err(|e| format!("gzip: {e}"))?;
        raw = v;
        &raw[..]
    } else {
        bytes
    };
    let mut out = Vec::new();
    let mut o = 0;
    while o + 512 <= b.len() {
        let h = &b[o..o + 512];
        if h.iter().all(|&c| c == 0) {
            return Ok(out);
        }
        let stored = parse_octal(&h[148..156])?;
        let mut copy = [0u8; 512];
        copy.copy_from_slice(h);
        copy[148..156].copy_from_slice(b"        ");
        let sum: u64 = copy.iter().map(|&c| u64::from(c)).sum();
        if sum != stored {
            return Err(format!("bad header checksum at {o}"));
        }
        let cstr = |f: &[u8]| {
            String::from_utf8_lossy(&f[..f.iter().position(|&c| c == 0).unwrap_or(f.len())])
                .into_owned()
        };
        let name = cstr(&h[..100]);
        let prefix = cstr(&h[345..500]);
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let mode = parse_octal(&h[100..108])? as u32;
        let size = usize::try_from(parse_octal(&h[124..136])?).map_err(|e| e.to_string())?;
        let data_start = o + 512;
        let data = b
            .get(data_start..data_start + size)
            .ok_or("truncated entry")?
            .to_vec();
        out.push(Item { path, data, mode });
        o = data_start + size.div_ceil(512) * 512;
    }
    Err("archive ends without its end marker".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(p: &str, d: &[u8], mode: u32) -> Item {
        Item {
            path: p.into(),
            data: d.to_vec(),
            mode,
        }
    }

    #[test]
    fn round_trips_with_dirs_modes_and_long_paths() {
        let long = format!("pkg/{}/{}.ex", "d".repeat(60), "f".repeat(80));
        let files = vec![
            file("pkg/iridis", b"\x7fELF", 0o755),
            file(
                "pkg/sample_project/lib/a.ex",
                b"defmodule A do\nend\n",
                0o644,
            ),
            file(&long, &[7u8; 1000], 0o644),
        ];
        let items = with_dirs(&files);
        let paths: Vec<&str> = items.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths[0], "pkg/");
        assert!(paths.contains(&"pkg/sample_project/lib/"));
        let gz = build_gz(&items, 1_700_000_000).unwrap();
        assert_eq!(read(&gz).unwrap(), items);
        // Reproducible: same input, same bytes.
        assert_eq!(build_gz(&items, 1_700_000_000).unwrap(), gz);
        assert_eq!(read(&gz).unwrap()[1].mode, 0o755);
    }

    #[test]
    fn rejects_unsafe_and_overlong_paths() {
        for bad in ["/etc/passwd", "a/../b", "a//b", "./a"] {
            assert!(build(&[file(bad, b"", 0o644)], 0).is_err(), "{bad}");
        }
        assert!(build(&[file(&"x".repeat(300), b"", 0o644)], 0).is_err());
    }

    #[test]
    fn system_tar_reads_it() {
        // GNU or BSD tar, where there is one.
        let Some(_) = crate::util::probe("tar", &["--version"]) else {
            return;
        };
        let dir = crate::util::target_dir().join("xtask-test-demo-tar");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let items = with_dirs(&[
            file("pkg/run.sh", b"#!/bin/sh\necho hi\n", 0o755),
            file("pkg/share/x.desktop", b"[Desktop Entry]\n", 0o644),
        ]);
        let gz_path = dir.join("p.tar.gz");
        std::fs::write(&gz_path, build_gz(&items, 1_700_000_000).unwrap()).unwrap();
        let st = std::process::Command::new("tar")
            .arg("xzf")
            .arg(&gz_path)
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(st.success());
        assert_eq!(
            std::fs::read(dir.join("pkg/run.sh")).unwrap(),
            b"#!/bin/sh\necho hi\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(dir.join("pkg/run.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(m & 0o111, 0o111, "{m:o}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
