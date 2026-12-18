//! A minimal ZIP writer (PKWARE APPNOTE: local headers, deflated data, central directory,
//! end record; no ZIP64, so every entry and the archive stay under 4 GiB). Entries get one
//! fixed timestamp so the same inputs give the same bytes.

use std::io::Write as _;

use flate2::Crc;
use flate2::write::DeflateEncoder;

use crate::util::Res;

/// MS-DOS date and time of `unix_secs` (UTC), as `(time, date)`.
pub fn dos_time(unix_secs: i64) -> (u16, u16) {
    let date = crate::util::Date {
        days: unix_secs.div_euclid(86_400),
    };
    let (y, m, d) = date.ymd();
    let s = unix_secs.rem_euclid(86_400);
    let time = (((s / 3600) << 11) | ((s / 60 % 60) << 5) | ((s % 60) / 2)) as u16;
    let date = ((((y - 1980).clamp(0, 127) as u32) << 9) | (m << 5) | d) as u16;
    (time, date)
}

/// Builds a deflated archive of `(name, bytes)` entries, in the given order.
pub fn build(entries: &[(String, Vec<u8>)], unix_secs: i64) -> Res<Vec<u8>> {
    let (time, date) = dos_time(unix_secs);
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let mut crc = Crc::new();
        crc.update(data);
        let mut enc = DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(data).map_err(|e| e.to_string())?;
        let packed = enc.finish().map_err(|e| e.to_string())?;
        let too_big = |n: usize| u32::try_from(n).map_err(|_| format!("{name}: too large for ZIP"));
        let (csize, usize_) = (too_big(packed.len())?, too_big(data.len())?);
        let offset = too_big(out.len())?;
        let name_len = u16::try_from(name.len()).map_err(|_| format!("{name}: name too long"))?;
        // Version 2.0, flags 0x0800 (UTF-8 names), method 8 (deflate).
        let common = |v: &mut Vec<u8>| {
            v.extend(20u16.to_le_bytes());
            v.extend(0x0800u16.to_le_bytes());
            v.extend(8u16.to_le_bytes());
            v.extend(time.to_le_bytes());
            v.extend(date.to_le_bytes());
            v.extend(crc.sum().to_le_bytes());
            v.extend(csize.to_le_bytes());
            v.extend(usize_.to_le_bytes());
            v.extend(name_len.to_le_bytes());
        };
        out.extend(0x0403_4b50u32.to_le_bytes());
        common(&mut out);
        out.extend(0u16.to_le_bytes()); // extra length
        out.extend(name.as_bytes());
        out.extend(&packed);

        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend(20u16.to_le_bytes()); // made by: MS-DOS, 2.0
        common(&mut central);
        central.extend([0u8; 8]); // extra, comment, disk, internal attributes
        central.extend(0u32.to_le_bytes()); // external attributes
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let count = u16::try_from(entries.len()).map_err(|_| "too many ZIP entries")?;
    let cd_offset = u32::try_from(out.len()).map_err(|_| "ZIP too large")?;
    let cd_size = u32::try_from(central.len()).map_err(|_| "ZIP too large")?;
    out.extend(central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0u8; 4]); // disk numbers
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(cd_size.to_le_bytes());
    out.extend(cd_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // comment length
    Ok(out)
}

/// Reads back an archive written by [`build`]: `(name, bytes)` in order. Checks every CRC.
pub fn read(zip: &[u8]) -> Res<Vec<(String, Vec<u8>)>> {
    use std::io::Read as _;
    let u16_at = |o: usize| -> Res<u16> {
        zip.get(o..o + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]))
            .ok_or_else(|| "ZIP truncated".to_owned())
    };
    let u32_at = |o: usize| -> Res<u32> {
        zip.get(o..o + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
            .ok_or_else(|| "ZIP truncated".to_owned())
    };
    let eocd = zip.len().checked_sub(22).ok_or("ZIP too short")?;
    if u32_at(eocd)? != 0x0605_4b50 {
        return Err("no end-of-central-directory record".into());
    }
    let count = u16_at(eocd + 10)? as usize;
    let mut cd = u32_at(eocd + 16)? as usize;
    let mut out = Vec::new();
    for _ in 0..count {
        if u32_at(cd)? != 0x0201_4b50 {
            return Err("bad central directory entry".into());
        }
        let crc = u32_at(cd + 16)?;
        let csize = u32_at(cd + 20)? as usize;
        let name_len = u16_at(cd + 28)? as usize;
        let skip = name_len + u16_at(cd + 30)? as usize + u16_at(cd + 32)? as usize;
        let name = String::from_utf8_lossy(zip.get(cd + 46..cd + 46 + name_len).ok_or("bad name")?)
            .into_owned();
        let local = u32_at(cd + 42)? as usize;
        let data_at = local + 30 + u16_at(local + 26)? as usize + u16_at(local + 28)? as usize;
        let packed = zip
            .get(data_at..data_at + csize)
            .ok_or("entry out of range")?;
        let mut data = Vec::new();
        flate2::read::DeflateDecoder::new(packed)
            .read_to_end(&mut data)
            .map_err(|e| format!("{name}: {e}"))?;
        let mut c = Crc::new();
        c.update(&data);
        if c.sum() != crc {
            return Err(format!("{name}: CRC mismatch"));
        }
        out.push((name, data));
        cd += 46 + skip;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_is_deterministic() {
        let entries = vec![
            ("iridis.exe".to_owned(), vec![7u8; 100_000]),
            (
                "sample_project/lib/a.ex".to_owned(),
                b"defmodule A do\nend\n".to_vec(),
            ),
            ("README.md".to_owned(), Vec::new()),
        ];
        let a = build(&entries, 1_797_000_000).unwrap();
        assert_eq!(a, build(&entries, 1_797_000_000).unwrap());
        assert!(a.len() < 2_000);
        assert_eq!(read(&a).unwrap(), entries);
    }

    #[test]
    fn dos_time_of_a_known_instant() {
        // 2026-12-18 06:15:10 UTC.
        let (time, date) = dos_time(1_797_574_510);
        assert_eq!(date >> 9, 2026 - 1980);
        assert_eq!((date >> 5) & 0xf, 12);
        assert_eq!(date & 0x1f, 18);
        assert_eq!(
            (time >> 11, (time >> 5) & 0x3f, (time & 0x1f) * 2),
            (6, 15, 10)
        );
    }
}
