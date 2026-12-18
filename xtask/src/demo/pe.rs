//! Just enough of the PE/COFF format (Microsoft's published specification) to check a
//! cross-built Windows exe: machine, optional-header magic, subsystem, and the imported and
//! delay-imported DLLs.

use crate::util::Res;

/// What we check in an exe.
#[derive(Debug, PartialEq, Eq)]
pub struct PeInfo {
    /// COFF machine (`0x8664` for x86-64).
    pub machine: u16,
    /// Optional header magic (`0x20b` for PE32+).
    pub magic: u16,
    /// Subsystem (2 = Windows GUI, 3 = console).
    pub subsystem: u16,
    /// Imported DLLs, lower-case, in import-table order.
    pub imports: Vec<String>,
    /// Delay-loaded DLLs, lower-case.
    pub delay_imports: Vec<String>,
}

/// x86-64.
pub const MACHINE_AMD64: u16 = 0x8664;
/// PE32+.
pub const MAGIC_PE32_PLUS: u16 = 0x20b;
/// `IMAGE_SUBSYSTEM_WINDOWS_GUI`.
pub const SUBSYSTEM_GUI: u16 = 2;

/// DLLs of the debug CRT: a release exe must not import them.
pub const DEBUG_CRT: &[&str] = &[
    "ucrtbased.dll",
    "vcruntime140d.dll",
    "vcruntime140_1d.dll",
    "msvcp140d.dll",
];

fn u16_at(b: &[u8], off: usize) -> Res<u16> {
    b.get(off..off + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| format!("PE truncated at {off:#x}"))
}

fn u32_at(b: &[u8], off: usize) -> Res<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("PE truncated at {off:#x}"))
}

struct Section {
    va: u32,
    size: u32,
    raw: u32,
}

fn file_offset(sections: &[Section], rva: u32) -> Res<usize> {
    sections
        .iter()
        .find(|s| rva >= s.va && rva < s.va + s.size)
        .map(|s| (rva - s.va + s.raw) as usize)
        .ok_or_else(|| format!("RVA {rva:#x} is in no section"))
}

fn name_at(b: &[u8], sections: &[Section], rva: u32) -> Res<String> {
    let off = file_offset(sections, rva)?;
    let rest = b.get(off..).ok_or("name out of range")?;
    let end = rest
        .iter()
        .position(|&c| c == 0)
        .ok_or("unterminated name")?;
    Ok(String::from_utf8_lossy(&rest[..end]).to_ascii_lowercase())
}

/// Parses the headers and import tables of `b`.
pub fn parse(b: &[u8]) -> Res<PeInfo> {
    if b.get(..2) != Some(b"MZ") {
        return Err("not a PE file (no MZ header)".into());
    }
    let pe = u32_at(b, 0x3c)? as usize;
    if b.get(pe..pe + 4) != Some(b"PE\0\0") {
        return Err("not a PE file (no PE signature)".into());
    }
    let coff = pe + 4;
    let machine = u16_at(b, coff)?;
    let nsections = u16_at(b, coff + 2)? as usize;
    let opt_size = u16_at(b, coff + 16)? as usize;
    let opt = coff + 20;
    let magic = u16_at(b, opt)?;
    if magic != MAGIC_PE32_PLUS {
        return Err(format!(
            "optional header magic {magic:#x}, expected PE32+ (0x20b)"
        ));
    }
    let subsystem = u16_at(b, opt + 68)?;
    let ndirs = u32_at(b, opt + 108)? as usize;
    let dir = |i: usize| -> Res<(u32, u32)> {
        if i >= ndirs {
            return Ok((0, 0));
        }
        Ok((u32_at(b, opt + 112 + 8 * i)?, u32_at(b, opt + 116 + 8 * i)?))
    };
    let sections: Vec<Section> = (0..nsections)
        .map(|i| {
            let s = opt + opt_size + 40 * i;
            let vsize = u32_at(b, s + 8)?;
            let raw_size = u32_at(b, s + 16)?;
            Ok(Section {
                va: u32_at(b, s + 12)?,
                size: vsize.max(raw_size),
                raw: u32_at(b, s + 20)?,
            })
        })
        .collect::<Res<_>>()?;
    // Import directory: 20-byte descriptors, name RVA at +12, ended by an all-zero one.
    let mut imports = Vec::new();
    let (rva, _) = dir(1)?;
    if rva != 0 {
        let mut d = file_offset(&sections, rva)?;
        loop {
            let name = u32_at(b, d + 12)?;
            if name == 0 && u32_at(b, d + 16)? == 0 {
                break;
            }
            imports.push(name_at(b, &sections, name)?);
            d += 20;
        }
    }
    // Delay-load directory: 32-byte descriptors, name RVA at +4.
    let mut delay_imports = Vec::new();
    let (rva, _) = dir(13)?;
    if rva != 0 {
        let mut d = file_offset(&sections, rva)?;
        loop {
            let name = u32_at(b, d + 4)?;
            if name == 0 {
                break;
            }
            delay_imports.push(name_at(b, &sections, name)?);
            d += 32;
        }
    }
    Ok(PeInfo {
        machine,
        magic,
        subsystem,
        imports,
        delay_imports,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal PE32+ image with one section holding an import table for `dlls`.
    fn tiny_pe(subsystem: u16, dlls: &[&str]) -> Vec<u8> {
        let mut b = vec![0u8; 0x400];
        b[..2].copy_from_slice(b"MZ");
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        b[coff..coff + 2].copy_from_slice(&MACHINE_AMD64.to_le_bytes());
        b[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
        let opt_size = 240u16;
        b[coff + 16..coff + 18].copy_from_slice(&opt_size.to_le_bytes());
        let opt = coff + 20;
        b[opt..opt + 2].copy_from_slice(&MAGIC_PE32_PLUS.to_le_bytes());
        b[opt + 68..opt + 70].copy_from_slice(&subsystem.to_le_bytes());
        b[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        // Import directory at RVA 0x1000 (file offset 0x200).
        b[opt + 120..opt + 124].copy_from_slice(&0x1000u32.to_le_bytes());
        let sec = opt + opt_size as usize;
        b[sec..sec + 5].copy_from_slice(b".idat");
        for (off, v) in [(8, 0x200u32), (12, 0x1000), (16, 0x200), (20, 0x200)] {
            b[sec + off..sec + off + 4].copy_from_slice(&v.to_le_bytes());
        }
        let names_rva = 0x1000 + 20 * (dlls.len() as u32 + 1);
        let mut cursor = names_rva;
        for (i, dll) in dlls.iter().enumerate() {
            let d = 0x200 + 20 * i;
            b[d + 12..d + 16].copy_from_slice(&cursor.to_le_bytes());
            b[d + 16..d + 20].copy_from_slice(&1u32.to_le_bytes());
            let at = (cursor - 0x1000 + 0x200) as usize;
            b[at..at + dll.len()].copy_from_slice(dll.as_bytes());
            cursor += dll.len() as u32 + 1;
        }
        b
    }

    #[test]
    fn reads_machine_subsystem_and_imports() {
        let pe = parse(&tiny_pe(
            SUBSYSTEM_GUI,
            &["KERNEL32.dll", "VCRUNTIME140.dll"],
        ))
        .unwrap();
        assert_eq!(pe.machine, MACHINE_AMD64);
        assert_eq!(pe.subsystem, SUBSYSTEM_GUI);
        assert_eq!(pe.imports, ["kernel32.dll", "vcruntime140.dll"]);
        assert!(pe.delay_imports.is_empty());
    }

    #[test]
    fn rejects_non_pe() {
        assert!(parse(b"MZ").is_err());
        assert!(parse(&[0u8; 512]).is_err());
    }
}
