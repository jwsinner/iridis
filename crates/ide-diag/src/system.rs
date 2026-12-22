//! Facts about the machine for `system.txt`: the OS and its version, the kernel, the CPU
//! count, the memory size, the desktop session and the locale. Every probe reads a file, an
//! environment variable or a system call; nothing starts a process.

/// One `label: value` line.
pub type Fact = (&'static str, String);

/// The machine's facts, in display order. Unknown facts are left out.
pub fn facts() -> Vec<Fact> {
    let mut out: Vec<Fact> = Vec::new();
    out.push(("OS", os_name()));
    if let Some(k) = kernel() {
        out.push(("Kernel", k));
    }
    out.push((
        "Architecture",
        format!("{} ({})", std::env::consts::ARCH, std::env::consts::FAMILY),
    ));
    if let Ok(n) = std::thread::available_parallelism() {
        out.push(("CPUs (logical)", n.get().to_string()));
    }
    if let Some(b) = memory_bytes() {
        out.push((
            "Memory",
            format!("{:.1} GiB", b as f64 / (1u64 << 30) as f64),
        ));
    }
    for (label, keys) in [
        ("Session", &["XDG_SESSION_TYPE"][..]),
        ("Desktop", &["XDG_CURRENT_DESKTOP", "DESKTOP_SESSION"][..]),
        ("Locale", &["LC_ALL", "LC_CTYPE", "LANG"][..]),
    ] {
        if let Some(v) = keys.iter().find_map(|k| env(k)) {
            out.push((label, v));
        }
    }
    if cfg!(target_os = "linux") {
        let display = match (env("WAYLAND_DISPLAY").is_some(), env("DISPLAY").is_some()) {
            (true, true) => "Wayland (and X11 for XWayland)",
            (true, false) => "Wayland",
            (false, true) => "X11",
            (false, false) => "none found",
        };
        out.push(("Display server", display.to_owned()));
    }
    out
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

/// The machine's host name, if it can be read without starting a process.
pub fn host_name() -> Option<String> {
    let clean = |s: String| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
    if let Some(h) = env("HOSTNAME").or_else(|| env("COMPUTERNAME")) {
        return clean(h);
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .and_then(clean)
    }
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is writable for its whole length, which is what we pass.
        let r = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if r != 0 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        clean(String::from_utf8_lossy(&buf[..end]).into_owned())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// The OS's own name for itself, with its version.
fn os_name() -> String {
    #[cfg(target_os = "linux")]
    {
        let pretty = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|t| os_release_pretty(&t));
        pretty.unwrap_or_else(|| "Linux".to_owned())
    }
    #[cfg(target_os = "macos")]
    {
        std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist")
            .ok()
            .and_then(|t| {
                let v = plist_string(&t, "ProductVersion")?;
                let b = plist_string(&t, "ProductBuildVersion").unwrap_or_default();
                Some(format!("macOS {v} ({b})"))
            })
            .unwrap_or_else(|| "macOS".to_owned())
    }
    #[cfg(windows)]
    {
        windows::version().unwrap_or_else(|| "Windows".to_owned())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        std::env::consts::OS.to_owned()
    }
}

fn kernel() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .ok()
            .map(|s| format!("Linux {}", s.trim()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn memory_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let t = std::fs::read_to_string("/proc/meminfo").ok()?;
        meminfo_total(&t)
    }
    #[cfg(target_os = "macos")]
    {
        let mut v: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        // SAFETY: the name is NUL-terminated; `v` and `len` describe a writable u64.
        let r = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut v as *mut u64).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (r == 0).then_some(v)
    }
    #[cfg(windows)]
    {
        windows::memory()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        None
    }
}

/// `PRETTY_NAME` from `/etc/os-release` text.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn os_release_pretty(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let v = l.strip_prefix("PRETTY_NAME=")?;
        Some(v.trim().trim_matches('"').to_owned()).filter(|v| !v.is_empty())
    })
}

/// `MemTotal` from `/proc/meminfo` text, in bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn meminfo_total(text: &str) -> Option<u64> {
    let l = text.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kb: u64 = l.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// The `<string>` after `<key>name</key>` in an XML property list.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn plist_string(text: &str, key: &str) -> Option<String> {
    let at = text.find(&format!("<key>{key}</key>"))?;
    let rest = &text[at..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")? + start;
    Some(rest[start..end].trim().to_owned())
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn reg_string(name: &str) -> Option<String> {
        let (key, name) = (wide(KEY), wide(name));
        let mut buf = [0u16; 256];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: both strings are NUL-terminated; `buf` and `len` describe a writable
        // buffer of `len` bytes.
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if r != 0 {
            return None;
        }
        let n = (len as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        Some(s.trim_end_matches('\0').trim().to_owned()).filter(|s| !s.is_empty())
    }

    fn reg_dword(name: &str) -> Option<u32> {
        let (key, name) = (wide(KEY), wide(name));
        let mut v: u32 = 0;
        let mut len = 4u32;
        // SAFETY: as above, for one DWORD.
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut v as *mut u32).cast(),
                &mut len,
            )
        };
        (r == 0).then_some(v)
    }

    /// "Windows 11 Pro 24H2 (build 26100.2605)". The registry's ProductName still says
    /// "Windows 10" on Windows 11; builds from 22000 are Windows 11.
    pub fn version() -> Option<String> {
        let mut product = reg_string("ProductName")?;
        let build = reg_string("CurrentBuildNumber").or_else(|| reg_string("CurrentBuild"));
        if let Some(b) = build.as_deref().and_then(|b| b.parse::<u32>().ok())
            && b >= 22000
        {
            product = product.replacen("Windows 10", "Windows 11", 1);
        }
        let mut out = product;
        if let Some(d) = reg_string("DisplayVersion") {
            out.push(' ');
            out.push_str(&d);
        }
        if let Some(b) = build {
            out.push_str(&format!(" (build {b}"));
            if let Some(u) = reg_dword("UBR") {
                out.push_str(&format!(".{u}"));
            }
            out.push(')');
        }
        Some(out)
    }

    pub fn memory() -> Option<u64> {
        // SAFETY: MEMORYSTATUSEX is plain data; dwLength is set before the call as required.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: `m` is a valid, writable MEMORYSTATUSEX.
        let ok = unsafe { GlobalMemoryStatusEx(&mut m) };
        (ok != 0).then_some(m.ullTotalPhys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        assert_eq!(
            os_release_pretty("NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n"),
            Some("Ubuntu 24.04.1 LTS".to_owned())
        );
        assert_eq!(os_release_pretty("NAME=x\n"), None);
        assert_eq!(
            meminfo_total("MemTotal:       16303264 kB\nMemFree: 1 kB\n"),
            Some(16303264 * 1024)
        );
        let plist = "<dict>\n\t<key>ProductBuildVersion</key>\n\t<string>24C101</string>\n\t<key>ProductVersion</key>\n\t<string>15.2</string>\n</dict>";
        assert_eq!(
            plist_string(plist, "ProductVersion").as_deref(),
            Some("15.2")
        );
        assert_eq!(
            plist_string(plist, "ProductBuildVersion").as_deref(),
            Some("24C101")
        );
        assert_eq!(plist_string(plist, "Missing"), None);
    }

    #[test]
    fn facts_name_the_os_and_architecture() {
        let f = facts();
        assert_eq!(f[0].0, "OS");
        assert!(!f[0].1.is_empty());
        assert!(f.iter().any(|(k, _)| *k == "Architecture"));
    }
}
