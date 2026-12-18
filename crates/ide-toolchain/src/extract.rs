//! Archive extraction into a staging directory (ADR 0380).
//!
//! Every entry path is checked before anything is written: no absolute paths, no `..`, no
//! Windows prefixes; symlink and hard-link targets must stay inside the destination. Unix
//! permission bits are kept (the `bin/` scripts must stay executable). The caller extracts
//! into a fresh directory, so nothing is ever overwritten.

use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use crate::catalog::ArchiveKind;

/// Why extraction stopped.
#[derive(Debug)]
pub enum ExtractError {
    /// The cancel callback said stop.
    Cancelled,
    /// The archive is malformed or contains an unsafe entry.
    Bad(String),
    /// Writing failed.
    Io(io::Error),
}

impl std::fmt::Display for ExtractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::Bad(m) => write!(f, "bad archive: {m}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<io::Error> for ExtractError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// A relative path made only of normal components, after removing `strip` leading ones.
/// `None` for the stripped prefix itself (and for `.`); `Err` for anything unsafe.
pub fn safe_relative(p: &Path, strip: usize) -> Result<Option<PathBuf>, ExtractError> {
    let mut out = PathBuf::new();
    let mut seen = 0usize;
    for c in p.components() {
        match c {
            Component::Normal(s) => {
                if seen < strip {
                    seen += 1;
                    continue;
                }
                out.push(s);
            }
            Component::CurDir => {}
            _ => return Err(ExtractError::Bad(format!("unsafe path {}", p.display()))),
        }
    }
    Ok((!out.as_os_str().is_empty()).then_some(out))
}

/// True if a link at `rel` (relative to the root) pointing to `target` stays inside.
fn link_stays_inside(rel: &Path, target: &Path) -> bool {
    if target.is_absolute() || target.has_root() {
        return false;
    }
    let mut depth: i64 = rel.components().count() as i64 - 1;
    for c in target.components() {
        match c {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => depth -= 1,
            Component::CurDir => {}
            _ => return false,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

/// Extracts `archive` (a file) into `dest` (created). `tick` is called with the number of
/// entries written so far; returning `false` cancels. Returns the entry count.
pub fn extract(
    archive: &Path,
    kind: ArchiveKind,
    dest: &Path,
    tick: &mut dyn FnMut(u64) -> bool,
) -> Result<u64, ExtractError> {
    fs::create_dir_all(dest)?;
    match kind {
        ArchiveKind::TarGz { strip } => tar_gz(archive, strip, dest, tick),
        ArchiveKind::Zip => zip(archive, dest, tick),
    }
}

fn tar_gz(
    archive: &Path,
    strip: usize,
    dest: &Path,
    tick: &mut dyn FnMut(u64) -> bool,
) -> Result<u64, ExtractError> {
    let f = fs::File::open(archive)?;
    let gz = flate2::read::GzDecoder::new(io::BufReader::with_capacity(1 << 20, f));
    let mut ar = tar::Archive::new(gz);
    let mut n = 0u64;
    for entry in ar.entries().map_err(|e| ExtractError::Bad(e.to_string()))? {
        let mut entry = entry.map_err(|e| ExtractError::Bad(e.to_string()))?;
        let path = entry
            .path()
            .map_err(|e| ExtractError::Bad(e.to_string()))?
            .into_owned();
        let Some(rel) = safe_relative(&path, strip)? else {
            continue;
        };
        let out = dest.join(&rel);
        let kind = entry.header().entry_type();
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        if kind.is_dir() {
            fs::create_dir_all(&out)?;
        } else if kind.is_symlink() {
            let target = entry
                .link_name()
                .map_err(|e| ExtractError::Bad(e.to_string()))?
                .ok_or_else(|| ExtractError::Bad("symlink without target".into()))?
                .into_owned();
            if !link_stays_inside(&rel, &target) {
                return Err(ExtractError::Bad(format!(
                    "link {} points outside the archive",
                    rel.display()
                )));
            }
            symlink(&target, &out)?;
        } else if kind.is_hard_link() {
            let target = entry
                .link_name()
                .map_err(|e| ExtractError::Bad(e.to_string()))?
                .ok_or_else(|| ExtractError::Bad("hard link without target".into()))?
                .into_owned();
            let Some(trel) = safe_relative(&target, strip)? else {
                return Err(ExtractError::Bad("hard link to the root".into()));
            };
            let src = dest.join(trel);
            if fs::hard_link(&src, &out).is_err() {
                fs::copy(&src, &out)?;
            }
        } else if kind.is_file() || kind == tar::EntryType::Continuous {
            let mode = entry.header().mode().ok();
            let mut file = fs::File::create(&out)?;
            io::copy(&mut entry, &mut file)?;
            drop(file);
            set_mode(&out, mode)?;
        } else {
            // Devices, FIFOs, PAX/GNU metadata: never in a toolchain build.
            continue;
        }
        n += 1;
        if n.is_multiple_of(64) && !tick(n) {
            return Err(ExtractError::Cancelled);
        }
    }
    if !tick(n) {
        return Err(ExtractError::Cancelled);
    }
    Ok(n)
}

fn zip(
    archive: &Path,
    dest: &Path,
    tick: &mut dyn FnMut(u64) -> bool,
) -> Result<u64, ExtractError> {
    let f = fs::File::open(archive)?;
    let mut z = zip::ZipArchive::new(io::BufReader::with_capacity(1 << 20, f))
        .map_err(|e| ExtractError::Bad(e.to_string()))?;
    let mut n = 0u64;
    for i in 0..z.len() {
        let mut e = z
            .by_index(i)
            .map_err(|e| ExtractError::Bad(e.to_string()))?;
        let name = PathBuf::from(
            e.name()
                .map_err(|err| ExtractError::Bad(err.to_string()))?
                .into_owned(),
        );
        let Some(rel) = safe_relative(&name, 0)? else {
            continue;
        };
        let out = dest.join(&rel);
        if e.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        if e.is_symlink() {
            let mut t = String::new();
            e.read_to_string(&mut t)?;
            let target = PathBuf::from(t);
            if !link_stays_inside(&rel, &target) {
                return Err(ExtractError::Bad(format!(
                    "link {} points outside the archive",
                    rel.display()
                )));
            }
            symlink(&target, &out)?;
        } else {
            let mode = e.unix_mode();
            let mut file = fs::File::create(&out)?;
            io::copy(&mut e, &mut file)?;
            drop(file);
            set_mode(&out, mode)?;
        }
        n += 1;
        if n.is_multiple_of(64) && !tick(n) {
            return Err(ExtractError::Cancelled);
        }
    }
    if !tick(n) {
        return Err(ExtractError::Cancelled);
    }
    Ok(n)
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    // Windows archives (the OTP zip, Elixir's zip) contain no links; copy if one appears.
    let src = link.parent().map(|p| p.join(target)).unwrap_or_default();
    fs::copy(src, link).map(|_| ())
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: Option<u32>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(m) = mode {
        // Owner-writable; no setuid/setgid/sticky, no group/other write.
        fs::set_permissions(p, fs::Permissions::from_mode((m & 0o755) | 0o200))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_mode(_: &Path, _: Option<u32>) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// A .tar.gz with `prefix/` and the given `(path, mode, data)` files.
    pub(crate) fn tar_gz_bytes(prefix: &str, files: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        for (p, mode, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(*mode);
            h.set_entry_type(tar::EntryType::Regular);
            h.set_cksum();
            let path = if prefix.is_empty() {
                (*p).to_owned()
            } else {
                format!("{prefix}/{p}")
            };
            b.append_data(&mut h, path, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    /// A .zip with the given `(path, mode, data)` files.
    pub(crate) fn zip_bytes(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (p, mode, data) in files {
            let o = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(*mode);
            w.start_file(*p, o).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ide-toolchain-x-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn paths_are_checked() {
        assert_eq!(
            safe_relative(Path::new("OTP-29.2/bin/erl"), 1).unwrap(),
            Some(PathBuf::from("bin/erl"))
        );
        assert_eq!(safe_relative(Path::new("OTP-29.2/"), 1).unwrap(), None);
        assert_eq!(
            safe_relative(Path::new("./bin/erl"), 0).unwrap(),
            Some(PathBuf::from("bin/erl"))
        );
        assert!(safe_relative(Path::new("../x"), 0).is_err());
        assert!(safe_relative(Path::new("a/../../x"), 0).is_err());
        assert!(safe_relative(Path::new("/etc/passwd"), 0).is_err());
        assert!(link_stays_inside(
            Path::new("bin/epmd"),
            Path::new("../erts-17/bin/epmd")
        ));
        assert!(!link_stays_inside(
            Path::new("bin/epmd"),
            Path::new("../../x")
        ));
        assert!(!link_stays_inside(Path::new("x"), Path::new("/etc")));
    }

    #[test]
    fn tar_with_strip_and_modes() {
        let d = tmp("tar");
        let ar = d.join("a.tar.gz");
        fs::write(
            &ar,
            tar_gz_bytes(
                "OTP-9.9",
                &[
                    ("bin/erl", 0o755, b"#!/bin/sh\n"),
                    ("releases/9/OTP_VERSION", 0o644, b"9.9\n"),
                ],
            ),
        )
        .unwrap();
        let out = d.join("out");
        let n = extract(&ar, ArchiveKind::TarGz { strip: 1 }, &out, &mut |_| true).unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            fs::read(out.join("releases/9/OTP_VERSION")).unwrap(),
            b"9.9\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = fs::metadata(out.join("bin/erl"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(m & 0o777, 0o755);
        }
        // Cancel.
        let r = extract(
            &ar,
            ArchiveKind::TarGz { strip: 1 },
            &d.join("c"),
            &mut |_| false,
        );
        assert!(matches!(r, Err(ExtractError::Cancelled)));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn zip_and_traversal() {
        let d = tmp("zip");
        let ar = d.join("e.zip");
        fs::write(
            &ar,
            zip_bytes(&[("bin/elixir", 0o755, b"x"), ("VERSION", 0o644, b"1.0.0")]),
        )
        .unwrap();
        let out = d.join("out");
        assert_eq!(
            extract(&ar, ArchiveKind::Zip, &out, &mut |_| true).unwrap(),
            2
        );
        assert_eq!(fs::read(out.join("VERSION")).unwrap(), b"1.0.0");
        // A tar entry escaping the root: the tar crate's builder refuses `..`, so craft the
        // header by hand.
        let mut h = tar::Header::new_gnu();
        h.as_gnu_mut().unwrap().name[..9].copy_from_slice(b"../evil.x");
        h.set_size(1);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        b.append(&h, &b"x"[..]).unwrap();
        let bytes = b.into_inner().unwrap().finish().unwrap();
        let ar = d.join("evil.tar.gz");
        fs::write(&ar, bytes).unwrap();
        let r = extract(
            &ar,
            ArchiveKind::TarGz { strip: 0 },
            &d.join("e"),
            &mut |_| true,
        );
        assert!(matches!(r, Err(ExtractError::Bad(_))), "{r:?}");
        assert!(!d.join("evil.x").exists());
        let _ = fs::remove_dir_all(&d);
    }
}
