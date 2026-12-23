//! Where a process's anonymous memory lives, by kind of mapping (Linux; ADR 1060).
//!
//! The soak reads `/proc/<pid>/smaps` at every sample and sums the `Anonymous:` pages of
//! each mapping into a [`Kind`]. glibc 2.39 names its own mappings when the app runs with
//! [`DECORATE`] in `GLIBC_TUNABLES` (`[anon: glibc: malloc arena]`, `[anon: glibc:
//! malloc]`, `[anon: glibc: pthread stack: …]`; needs a kernel with `CONFIG_ANON_VMA_NAME`).
//! Only an arena heap's first pages carry the name: the rest of the heap, made writable as
//! it grows, is a separate unnamed mapping in the same [`ARENA_HEAP`]-aligned block, so the
//! block decides.
//!
//! What the kinds tell apart:
//! - **arenas** (with the main arena's **brk heap**): malloc's small blocks, live or freed
//!   and kept. Growth here with a flat live heap (`heap_kib`) is memory glibc keeps.
//! - **malloc mmap**: blocks above the mmap threshold, unmapped when freed.
//! - **other anonymous**: mmaps outside malloc (GPU buffers, the JIT's code, libraries'
//!   pools), or every anonymous mapping when the names are missing.
//! - **shared** (memfd, SysV and POSIX shared memory, devices): resident, counted
//!   separately; not in RssAnon.
//! - **file (private)**: file mappings' copied-on-write pages (relocations, `.data`).

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The `GLIBC_TUNABLES` entry that names glibc's mappings (glibc 2.39).
pub const DECORATE: &str = "glibc.mem.decorate_maps=1";

/// glibc's `HEAP_MAX_SIZE` on 64-bit: a non-main arena's heaps are this size and aligned
/// to it.
pub const ARENA_HEAP: u64 = 64 << 20;

/// A kind of mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    BrkHeap,
    Arenas,
    MallocMmap,
    Stacks,
    OtherAnon,
    Shared,
    FilePrivate,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::BrkHeap,
        Kind::Arenas,
        Kind::MallocMmap,
        Kind::Stacks,
        Kind::OtherAnon,
        Kind::Shared,
        Kind::FilePrivate,
    ];

    /// The CSV column.
    pub fn column(self) -> &'static str {
        match self {
            Kind::BrkHeap => "brk_heap_kib",
            Kind::Arenas => "arenas_kib",
            Kind::MallocMmap => "malloc_mmap_kib",
            Kind::Stacks => "stacks_kib",
            Kind::OtherAnon => "other_anon_kib",
            Kind::Shared => "shared_kib",
            Kind::FilePrivate => "file_private_kib",
        }
    }

    /// The report's name.
    pub fn label(self) -> &'static str {
        match self {
            Kind::BrkHeap => "main arena (brk heap)",
            Kind::Arenas => "thread arenas",
            Kind::MallocMmap => "malloc mmap (large blocks)",
            Kind::Stacks => "thread stacks",
            Kind::OtherAnon => "other anonymous (not malloc)",
            Kind::Shared => "shared memory (resident)",
            Kind::FilePrivate => "file mappings, private pages",
        }
    }
}

/// One mapping.
#[derive(Clone, Debug, PartialEq)]
pub struct Mapping {
    pub start: u64,
    pub end: u64,
    pub kind: Kind,
    pub name: String,
    /// Its anonymous pages; for [`Kind::Shared`], its resident ones.
    pub kib: u64,
}

/// A process's mappings at one moment.
#[derive(Clone, Debug, Default)]
pub struct Breakdown {
    pub maps: Vec<Mapping>,
}

impl Breakdown {
    /// Reads `/proc/<pid>/smaps` (`None` off Linux or when it cannot be read).
    pub fn read(pid: u32) -> Option<Breakdown> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let text = std::fs::read_to_string(format!("/proc/{pid}/smaps")).ok()?;
        Some(Breakdown::parse(&text))
    }

    /// Parses smaps text.
    pub fn parse(text: &str) -> Breakdown {
        // (start, end, perms, name, rss, anonymous)
        let mut raw: Vec<(u64, u64, String, u64, u64)> = Vec::new();
        for line in text.lines() {
            if let Some((range, rest)) = header(line) {
                let mut f = rest.split_whitespace();
                let _perms = f.next();
                let _off = f.next();
                let _dev = f.next();
                let _inode = f.next();
                let name = f.collect::<Vec<_>>().join(" ");
                raw.push((range.0, range.1, name, 0, 0));
            } else if let Some(last) = raw.last_mut() {
                if let Some(v) = field(line, "Rss:") {
                    last.3 = v;
                } else if let Some(v) = field(line, "Anonymous:") {
                    last.4 = v;
                }
            }
        }
        let blocks: std::collections::HashSet<u64> = raw
            .iter()
            .filter(|m| m.2.starts_with("[anon: glibc: malloc arena"))
            .map(|m| m.0 / ARENA_HEAP)
            .collect();
        let maps = raw
            .into_iter()
            .map(|(start, end, name, rss, anon)| {
                let kind = kind_of(&name, blocks.contains(&(start / ARENA_HEAP)));
                Mapping {
                    start,
                    end,
                    kind,
                    kib: if kind == Kind::Shared { rss } else { anon },
                    name,
                }
            })
            .collect();
        Breakdown { maps }
    }

    /// KiB per kind.
    pub fn totals(&self) -> BTreeMap<Kind, u64> {
        let mut t: BTreeMap<Kind, u64> = Kind::ALL.iter().map(|&k| (k, 0)).collect();
        for m in &self.maps {
            *t.entry(m.kind).or_default() += m.kib;
        }
        t
    }

    /// Thread arenas (heaps of [`ARENA_HEAP`] blocks with a named first mapping).
    pub fn arenas(&self) -> usize {
        self.maps
            .iter()
            .filter(|m| m.name.starts_with("[anon: glibc: malloc arena"))
            .count()
    }

    /// The groups growth is reported by: one per arena heap block, the brk heap, and every
    /// other mapping by its start and name.
    fn groups(&self) -> BTreeMap<(Kind, u64, String), u64> {
        let mut g: BTreeMap<(Kind, u64, String), u64> = BTreeMap::new();
        for m in &self.maps {
            let key = match m.kind {
                Kind::Arenas => (m.kind, m.start / ARENA_HEAP * ARENA_HEAP, String::new()),
                _ => (m.kind, m.start, m.name.clone()),
            };
            *g.entry(key).or_default() += m.kib;
        }
        g
    }
}

/// The `n` groups that grew most from `a` to `b` (KiB, with the total growth of each kind
/// first), as text lines.
pub fn growth(a: &Breakdown, b: &Breakdown, n: usize) -> String {
    let (ga, gb) = (a.groups(), b.groups());
    let mut out = String::new();
    let (ta, tb) = (a.totals(), b.totals());
    let _ = writeln!(out, "# growth by kind (KiB): from → to (delta)");
    for k in Kind::ALL {
        let (x, y) = (ta[&k], tb[&k]);
        let _ = writeln!(
            out,
            "{:<32} {:>9} → {:>9} ({:+})",
            k.label(),
            x,
            y,
            y as i64 - x as i64
        );
    }
    let _ = writeln!(out, "thread arenas: {} → {}", a.arenas(), b.arenas());
    let mut d: Vec<(i64, &(Kind, u64, String))> = gb
        .iter()
        .map(|(k, &v)| (v as i64 - ga.get(k).copied().unwrap_or(0) as i64, k))
        .chain(
            ga.iter()
                .filter(|(k, _)| !gb.contains_key(*k))
                .map(|(k, &v)| (-(v as i64), k)),
        )
        .filter(|(d, _)| *d != 0)
        .collect();
    d.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(y.1)));
    let _ = writeln!(out, "\n# the {n} mappings that grew most (KiB)");
    for (delta, (kind, start, name)) in d.iter().take(n) {
        let _ = writeln!(
            out,
            "{delta:>+9}  {start:#014x}  {:<30} {name}",
            kind.label()
        );
    }
    out
}

fn header(line: &str) -> Option<((u64, u64), &str)> {
    let (range, rest) = line.split_once(' ')?;
    let (a, b) = range.split_once('-')?;
    let a = u64::from_str_radix(a, 16).ok()?;
    let b = u64::from_str_radix(b, 16).ok()?;
    Some(((a, b), rest))
}

fn field(line: &str, name: &str) -> Option<u64> {
    line.strip_prefix(name)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn kind_of(name: &str, in_arena_block: bool) -> Kind {
    if name == "[heap]" {
        Kind::BrkHeap
    } else if name.starts_with("[anon: glibc: malloc arena") {
        Kind::Arenas
    } else if name.starts_with("[anon: glibc: malloc]") {
        Kind::MallocMmap
    } else if name.starts_with("[anon: glibc: pthread stack") || name == "[stack]" {
        Kind::Stacks
    } else if name.is_empty() && in_arena_block {
        Kind::Arenas
    } else if name.contains("memfd:")
        || name.starts_with("/dev/")
        || name.starts_with("/SYSV")
        || name.starts_with("anon_inode:")
        || name.starts_with("[anon_shmem")
    {
        Kind::Shared
    } else if name.starts_with('/') {
        Kind::FilePrivate
    } else {
        Kind::OtherAnon
    }
}

/// Adds [`DECORATE`] to a `GLIBC_TUNABLES` value.
pub fn with_decorate(current: Option<&str>) -> String {
    match current.filter(|c| !c.is_empty()) {
        Some(c) if c.contains("glibc.mem.decorate_maps") => c.to_owned(),
        Some(c) => format!("{c}:{DECORATE}"),
        None => DECORATE.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMAPS: &str = "\
5a0000000000-5a0000100000 rw-p 00000000 00:00 0                          [heap]
Rss:                1024 kB
Anonymous:          1000 kB
7f0000000000-7f0000021000 rw-p 00000000 00:00 0                          [anon: glibc: malloc arena]
Rss:                 132 kB
Anonymous:           132 kB
7f0000021000-7f0000800000 rw-p 00000000 00:00 0
Rss:                2048 kB
Anonymous:          2048 kB
7f0000800000-7f0004000000 ---p 00000000 00:00 0
Rss:                   0 kB
Anonymous:             0 kB
7f1000000000-7f1000400000 rw-p 00000000 00:00 0
Rss:                 300 kB
Anonymous:           300 kB
7f2000000000-7f2000200000 rw-p 00000000 00:00 0                          [anon: glibc: malloc]
Rss:                2048 kB
Anonymous:          2048 kB
7f3000000000-7f3000800000 rw-p 00000000 00:00 0                          [anon: glibc: pthread stack: 42]
Rss:                  64 kB
Anonymous:            64 kB
7f4000000000-7f4000100000 rw-s 00000000 00:01 77                         /memfd:wayland-shm (deleted)
Rss:                 512 kB
Anonymous:             0 kB
7f5000000000-7f5000010000 rw-p 00010000 08:01 99                         /usr/lib/libfoo.so
Rss:                  16 kB
Anonymous:             8 kB
";

    #[test]
    fn kinds_follow_glibc_names_and_arena_blocks() {
        let b = Breakdown::parse(SMAPS);
        let t = b.totals();
        assert_eq!(t[&Kind::BrkHeap], 1000);
        // The named first pages and the unnamed rest of the same 64 MiB block.
        assert_eq!(t[&Kind::Arenas], 132 + 2048);
        assert_eq!(t[&Kind::MallocMmap], 2048);
        assert_eq!(t[&Kind::Stacks], 64);
        // An unnamed mapping outside any arena block.
        assert_eq!(t[&Kind::OtherAnon], 300);
        // Shared memory counts its resident pages.
        assert_eq!(t[&Kind::Shared], 512);
        assert_eq!(t[&Kind::FilePrivate], 8);
        assert_eq!(b.arenas(), 1);
    }

    #[test]
    fn growth_lists_arena_blocks_and_kinds() {
        let a = Breakdown::parse(SMAPS);
        let grown = SMAPS.replace(
            "Rss:                2048 kB\nAnonymous:          2048 kB\n7f0000800000",
            "Rss:                6144 kB\nAnonymous:          6144 kB\n7f0000800000",
        );
        let b = Breakdown::parse(&grown);
        let g = growth(&a, &b, 5);
        assert!(g.contains("thread arenas"), "{g}");
        let first = g
            .lines()
            .skip_while(|l| !l.starts_with("# the"))
            .nth(1)
            .unwrap();
        assert!(
            first.contains("+4096") && first.contains("0x7f0000000000"),
            "{g}"
        );
    }

    #[test]
    fn decorate_is_added_once() {
        assert_eq!(with_decorate(None), DECORATE);
        assert_eq!(
            with_decorate(Some("glibc.malloc.arena_max=2")),
            format!("glibc.malloc.arena_max=2:{DECORATE}")
        );
        assert_eq!(with_decorate(Some(DECORATE)), DECORATE);
    }
}
