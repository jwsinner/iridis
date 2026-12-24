//! Just enough of ELF64 (little-endian) to check the Linux package's binary (ADR 1211):
//! the program interpreter, the `NEEDED` libraries, `RPATH`/`RUNPATH`, and the symbol
//! versions it asks of each library (`.gnu.version_r`), such as `GLIBC_2.34`.

use std::collections::{BTreeMap, BTreeSet};

/// `e_machine` of x86-64.
pub const EM_X86_64: u16 = 62;

const PT_INTERP: u32 = 3;
const SHT_DYNAMIC: u32 = 6;
const SHT_GNU_VERNEED: u32 = 0x6fff_fffe;
const DT_NULL: u64 = 0;
const DT_NEEDED: u64 = 1;
const DT_RPATH: u64 = 15;
const DT_RUNPATH: u64 = 29;

/// What the dynamic loader needs to start the binary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    /// `e_machine`.
    pub machine: u16,
    /// `PT_INTERP`, e.g. `/lib64/ld-linux-x86-64.so.2`.
    pub interp: Option<String>,
    /// `DT_NEEDED`, in order.
    pub needed: Vec<String>,
    /// `DT_RPATH` and `DT_RUNPATH` values.
    pub rpaths: Vec<String>,
    /// Library file → the symbol versions asked of it (`libc.so.6` → `GLIBC_2.34`, …).
    pub versions: BTreeMap<String, BTreeSet<String>>,
    /// Section names (`.text`, `.debug_line`, …), where the file names them.
    pub sections: Vec<String>,
}

fn u16_at(b: &[u8], o: usize) -> Result<u16, String> {
    b.get(o..o + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| format!("truncated at {o:#x}"))
}

fn u32_at(b: &[u8], o: usize) -> Result<u32, String> {
    b.get(o..o + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("truncated at {o:#x}"))
}

fn u64_at(b: &[u8], o: usize) -> Result<u64, String> {
    b.get(o..o + 8)
        .map(|s| {
            let mut a = [0u8; 8];
            a.copy_from_slice(s);
            u64::from_le_bytes(a)
        })
        .ok_or_else(|| format!("truncated at {o:#x}"))
}

fn usize_at(b: &[u8], o: usize) -> Result<usize, String> {
    usize::try_from(u64_at(b, o)?).map_err(|e| e.to_string())
}

/// The NUL-terminated string at `off` in the string table `tab` (a byte range of `b`).
fn str_at(b: &[u8], tab: (usize, usize), off: usize) -> Result<String, String> {
    let (start, len) = tab;
    let table = b
        .get(start..start.saturating_add(len))
        .ok_or("string table out of range")?;
    let s = table.get(off..).ok_or("string offset out of range")?;
    let end = s
        .iter()
        .position(|&c| c == 0)
        .ok_or("unterminated string")?;
    String::from_utf8(s[..end].to_vec()).map_err(|e| e.to_string())
}

struct Section {
    name: usize,
    kind: u32,
    offset: usize,
    size: usize,
    link: usize,
    info: usize,
}

/// Parses an ELF64 little-endian file.
pub fn parse(b: &[u8]) -> Result<Info, String> {
    if b.get(..4) != Some(b"\x7fELF") {
        return Err("not an ELF file".into());
    }
    if b.get(4) != Some(&2) || b.get(5) != Some(&1) {
        return Err("not a 64-bit little-endian ELF file".into());
    }
    let mut info = Info {
        machine: u16_at(b, 18)?,
        ..Info::default()
    };
    let phoff = usize_at(b, 32)?;
    let shoff = usize_at(b, 40)?;
    let phentsize = usize::from(u16_at(b, 54)?);
    let phnum = usize::from(u16_at(b, 56)?);
    let shentsize = usize::from(u16_at(b, 58)?);
    let shnum = usize::from(u16_at(b, 60)?);
    let shstrndx = usize::from(u16_at(b, 62)?);
    for i in 0..phnum {
        let p = phoff + i * phentsize;
        if u32_at(b, p)? == PT_INTERP {
            let off = usize_at(b, p + 8)?;
            let size = usize_at(b, p + 32)?;
            let raw = b
                .get(off..off.saturating_add(size))
                .ok_or("PT_INTERP out of range")?;
            let raw = raw.split(|&c| c == 0).next().unwrap_or_default();
            info.interp = Some(String::from_utf8_lossy(raw).into_owned());
        }
    }
    if shoff == 0 || shnum == 0 {
        return Err("no section headers (stripped with --strip-sections?)".into());
    }
    let mut sections = Vec::with_capacity(shnum);
    for i in 0..shnum {
        let s = shoff + i * shentsize;
        sections.push(Section {
            name: u32_at(b, s)? as usize,
            kind: u32_at(b, s + 4)?,
            offset: usize_at(b, s + 24)?,
            size: usize_at(b, s + 32)?,
            link: u32_at(b, s + 40)? as usize,
            info: u32_at(b, s + 44)? as usize,
        });
    }
    let strtab = |link: usize| -> Result<(usize, usize), String> {
        let s = sections.get(link).ok_or("bad sh_link")?;
        Ok((s.offset, s.size))
    };
    if let Some(names) = sections.get(shstrndx).filter(|_| shstrndx != 0) {
        let tab = (names.offset, names.size);
        for s in &sections {
            info.sections.push(str_at(b, tab, s.name)?);
        }
    }
    for s in &sections {
        match s.kind {
            SHT_DYNAMIC => {
                let tab = strtab(s.link)?;
                let mut o = s.offset;
                while o + 16 <= s.offset + s.size {
                    let tag = u64_at(b, o)?;
                    let val = usize_at(b, o + 8)?;
                    match tag {
                        DT_NULL => break,
                        DT_NEEDED => info.needed.push(str_at(b, tab, val)?),
                        DT_RPATH | DT_RUNPATH => info.rpaths.push(str_at(b, tab, val)?),
                        _ => {}
                    }
                    o += 16;
                }
            }
            SHT_GNU_VERNEED => {
                let tab = strtab(s.link)?;
                // sh_info is the number of Verneed entries.
                let mut o = s.offset;
                for _ in 0..s.info {
                    let cnt = u16_at(b, o + 2)?;
                    let file = str_at(b, tab, u32_at(b, o + 4)? as usize)?;
                    let aux = u32_at(b, o + 8)? as usize;
                    let next = u32_at(b, o + 12)? as usize;
                    let set = info.versions.entry(file).or_default();
                    let mut a = o + aux;
                    for _ in 0..cnt {
                        set.insert(str_at(b, tab, u32_at(b, a + 8)? as usize)?);
                        let anext = u32_at(b, a + 12)? as usize;
                        if anext == 0 {
                            break;
                        }
                        a += anext;
                    }
                    if next == 0 {
                        break;
                    }
                    o += next;
                }
            }
            _ => {}
        }
    }
    Ok(info)
}

/// `GLIBC_2.35` → `(2, 35)`; `None` for other names (`GLIBC_PRIVATE`, `GCC_3.0`).
pub fn glibc_version(name: &str) -> Option<(u32, u32)> {
    let v = name.strip_prefix("GLIBC_")?;
    let mut parts = v.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().map_or(Some(0), |m| m.parse().ok())?;
    Some((major, minor))
}

/// Whether the file still has DWARF debug information.
pub fn has_debug_info(info: &Info) -> bool {
    info.sections.iter().any(|n| n.starts_with(".debug_"))
}

/// The highest `GLIBC_x.y` the binary asks of any library.
pub fn max_glibc(info: &Info) -> Option<(u32, u32)> {
    info.versions
        .values()
        .flatten()
        .filter_map(|n| glibc_version(n))
        .max()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Builds a small ELF64 file with a `PT_INTERP`, a `.dynamic` with the given `NEEDED`
    /// (and `RUNPATH`) and a `.gnu.version_r` asking `versions` of each library.
    pub fn fake_elf(
        interp: &str,
        needed: &[&str],
        runpath: Option<&str>,
        versions: &[(&str, &[&str])],
        extra_section: Option<&str>,
    ) -> Vec<u8> {
        let mut dynstr = vec![0u8];
        let mut add = |s: &str| {
            let off = dynstr.len() as u32;
            dynstr.extend_from_slice(s.as_bytes());
            dynstr.push(0);
            off
        };
        let needed_offs: Vec<u32> = needed.iter().map(|n| add(n)).collect();
        let runpath_off = runpath.map(&mut add);
        let ver_offs: Vec<(u32, Vec<u32>)> = versions
            .iter()
            .map(|(f, vs)| (add(f), vs.iter().map(|v| add(v)).collect()))
            .collect();
        // The same table names the sections (e_shstrndx = 1).
        let names = [
            add(".dynstr"),
            add(".dynamic"),
            add(".gnu.version_r"),
            add(extra_section.unwrap_or(".comment")),
        ];

        let mut dynamic = Vec::new();
        for off in &needed_offs {
            dynamic.extend_from_slice(&DT_NEEDED.to_le_bytes());
            dynamic.extend_from_slice(&u64::from(*off).to_le_bytes());
        }
        if let Some(off) = runpath_off {
            dynamic.extend_from_slice(&DT_RUNPATH.to_le_bytes());
            dynamic.extend_from_slice(&u64::from(off).to_le_bytes());
        }
        dynamic.extend_from_slice(&[0u8; 16]);

        let mut verneed = Vec::new();
        for (i, (file, vs)) in ver_offs.iter().enumerate() {
            let size = 16 + 16 * vs.len() as u32;
            verneed.extend_from_slice(&1u16.to_le_bytes());
            verneed.extend_from_slice(&(vs.len() as u16).to_le_bytes());
            verneed.extend_from_slice(&file.to_le_bytes());
            verneed.extend_from_slice(&16u32.to_le_bytes());
            let next = if i + 1 == ver_offs.len() { 0 } else { size };
            verneed.extend_from_slice(&next.to_le_bytes());
            for (j, v) in vs.iter().enumerate() {
                verneed.extend_from_slice(&0u32.to_le_bytes()); // hash (unused here)
                verneed.extend_from_slice(&0u16.to_le_bytes());
                verneed.extend_from_slice(&(j as u16 + 2).to_le_bytes());
                verneed.extend_from_slice(&v.to_le_bytes());
                let anext: u32 = if j + 1 == vs.len() { 0 } else { 16 };
                verneed.extend_from_slice(&anext.to_le_bytes());
            }
        }

        let interp_bytes = [interp.as_bytes(), b"\0"].concat();
        let phoff = 64u64;
        let mut data = Vec::new();
        let base = 64 + 56;
        let interp_off = base;
        data.extend_from_slice(&interp_bytes);
        let dynstr_off = base + data.len();
        data.extend_from_slice(&dynstr);
        let dynamic_off = base + data.len();
        data.extend_from_slice(&dynamic);
        let verneed_off = base + data.len();
        data.extend_from_slice(&verneed);
        let shoff = base + data.len();

        let mut out = Vec::new();
        out.extend_from_slice(b"\x7fELF\x02\x01\x01");
        out.resize(16, 0);
        out.extend_from_slice(&3u16.to_le_bytes()); // ET_DYN
        out.extend_from_slice(&EM_X86_64.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes()); // entry
        out.extend_from_slice(&phoff.to_le_bytes());
        out.extend_from_slice(&(shoff as u64).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // flags
        out.extend_from_slice(&64u16.to_le_bytes());
        out.extend_from_slice(&56u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // phnum
        out.extend_from_slice(&64u16.to_le_bytes());
        out.extend_from_slice(&5u16.to_le_bytes()); // shnum
        out.extend_from_slice(&1u16.to_le_bytes()); // shstrndx
        assert_eq!(out.len(), 64);
        // PT_INTERP
        out.extend_from_slice(&PT_INTERP.to_le_bytes());
        out.extend_from_slice(&4u32.to_le_bytes());
        for v in [
            interp_off as u64,
            0,
            0,
            interp_bytes.len() as u64,
            interp_bytes.len() as u64,
            1,
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&data);
        let mut section = |name: u32, kind: u32, off: usize, size: usize, link: u32, info: u32| {
            out.extend_from_slice(&name.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&0u64.to_le_bytes()); // flags
            out.extend_from_slice(&0u64.to_le_bytes()); // addr
            out.extend_from_slice(&(off as u64).to_le_bytes());
            out.extend_from_slice(&(size as u64).to_le_bytes());
            out.extend_from_slice(&link.to_le_bytes());
            out.extend_from_slice(&info.to_le_bytes());
            out.extend_from_slice(&8u64.to_le_bytes());
            out.extend_from_slice(&0u64.to_le_bytes());
        };
        section(0, 0, 0, 0, 0, 0);
        section(names[0], 3, dynstr_off, dynstr.len(), 0, 0); // SHT_STRTAB
        section(names[1], SHT_DYNAMIC, dynamic_off, dynamic.len(), 1, 0);
        section(
            names[2],
            SHT_GNU_VERNEED,
            verneed_off,
            verneed.len(),
            1,
            ver_offs.len() as u32,
        );
        section(names[3], 1, 0, 0, 0, 0); // SHT_PROGBITS, empty
        out
    }

    #[test]
    fn reads_needed_interp_runpath_and_versions() {
        let b = fake_elf(
            "/lib64/ld-linux-x86-64.so.2",
            &["libxcb.so.1", "libc.so.6"],
            Some("$ORIGIN/lib"),
            &[
                ("libc.so.6", &["GLIBC_2.2.5", "GLIBC_2.34", "GLIBC_2.17"]),
                ("libgcc_s.so.1", &["GCC_3.0"]),
            ],
            None,
        );
        let i = parse(&b).unwrap();
        assert_eq!(i.machine, EM_X86_64);
        assert_eq!(i.interp.as_deref(), Some("/lib64/ld-linux-x86-64.so.2"));
        assert_eq!(i.needed, ["libxcb.so.1", "libc.so.6"]);
        assert_eq!(i.rpaths, ["$ORIGIN/lib"]);
        assert_eq!(i.versions["libc.so.6"].len(), 3);
        assert!(i.versions["libgcc_s.so.1"].contains("GCC_3.0"));
        assert_eq!(max_glibc(&i), Some((2, 34)));
        assert_eq!(
            i.sections,
            ["", ".dynstr", ".dynamic", ".gnu.version_r", ".comment"]
        );
        assert!(!has_debug_info(&i));
        let d = parse(&fake_elf("/x", &[], None, &[], Some(".debug_line"))).unwrap();
        assert!(has_debug_info(&d));
    }

    #[test]
    fn glibc_versions_compare_numerically() {
        assert_eq!(glibc_version("GLIBC_2.9"), Some((2, 9)));
        assert_eq!(glibc_version("GLIBC_2.35"), Some((2, 35)));
        assert!(glibc_version("GLIBC_2.9") < glibc_version("GLIBC_2.35"));
        assert_eq!(glibc_version("GLIBC_2.2.5"), Some((2, 2)));
        assert_eq!(glibc_version("GLIBC_PRIVATE"), None);
        assert_eq!(glibc_version("GCC_3.0"), None);
    }

    #[test]
    fn rejects_what_is_not_elf64_le() {
        assert!(parse(b"MZ\x90\x00").is_err());
        assert!(parse(b"\x7fELF\x01\x01\x01").is_err());
        let mut b = fake_elf("/x", &[], None, &[], None);
        b.truncate(100);
        assert!(parse(&b).is_err());
    }

    #[test]
    fn reads_a_real_system_binary() {
        // Any dynamically linked x86-64 Linux binary; skipped where there is none.
        if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            return;
        }
        let Ok(b) = std::fs::read("/bin/sh") else {
            return;
        };
        let Ok(i) = parse(&b) else { return };
        if i.interp.is_some() {
            assert!(i.needed.iter().any(|n| n.starts_with("libc.so")), "{i:?}");
            assert!(max_glibc(&i).is_some(), "{i:?}");
        }
    }
}
