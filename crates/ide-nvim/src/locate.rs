//! Where Neovim and its config are: `nvim` on the PATH (and the usual install places a GUI
//! app's PATH misses), and the config directory Neovim itself uses: `$XDG_CONFIG_HOME/nvim`
//! or `~/.config/nvim` on Linux and macOS, `%LOCALAPPDATA%\nvim` on Windows, with
//! `NVIM_APPNAME` in place of `nvim` when set.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The executable's file name.
pub const EXE: &str = if cfg!(windows) { "nvim.exe" } else { "nvim" };

/// Places Neovim is installed that a GUI app's PATH often lacks (Homebrew, bob, Scoop,
/// the Windows installer), under `home` where they are per user.
pub fn usual_dirs(home: Option<&Path>, local_app_data: Option<&Path>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        v.push(PathBuf::from(r"C:\Program Files\Neovim\bin"));
        if let Some(l) = local_app_data {
            v.push(l.join(r"Programs\Neovim\bin"));
            v.push(l.join(r"Microsoft\WinGet\Links"));
        }
        if let Some(h) = home {
            v.push(h.join(r"scoop\shims"));
            v.push(h.join(r"AppData\Local\bob\nvim-bin"));
        }
    } else {
        v.push(PathBuf::from("/opt/homebrew/bin"));
        v.push(PathBuf::from("/usr/local/bin"));
        v.push(PathBuf::from("/usr/bin"));
        v.push(PathBuf::from("/snap/bin"));
        if let Some(h) = home {
            v.push(h.join(".local/bin"));
            v.push(h.join(".local/share/bob/nvim-bin"));
            v.push(h.join(".nix-profile/bin"));
        }
    }
    v
}

/// The first `nvim` in `path` (a PATH value), then in `extra`.
pub fn find_nvim(path: Option<&OsStr>, extra: &[PathBuf]) -> Option<PathBuf> {
    let dirs = path
        .map(|p| std::env::split_paths(p).collect::<Vec<_>>())
        .unwrap_or_default();
    dirs.iter()
        .chain(extra.iter())
        .map(|d| d.join(EXE))
        .find(|p| p.is_file())
}

/// Neovim's config directory for this user (whether or not it exists).
pub fn config_dir(
    xdg_config_home: Option<&Path>,
    home: Option<&Path>,
    local_app_data: Option<&Path>,
    appname: Option<&str>,
) -> Option<PathBuf> {
    let name = appname.filter(|a| !a.is_empty()).unwrap_or("nvim");
    if let Some(x) = xdg_config_home.filter(|x| x.is_absolute()) {
        return Some(x.join(name));
    }
    if cfg!(windows) {
        return local_app_data.map(|l| l.join(name));
    }
    home.map(|h| h.join(".config").join(name))
}

/// The config's entry file: `init.lua`, else `init.vim`.
pub fn init_file(config: &Path) -> Option<PathBuf> {
    ["init.lua", "init.vim"]
        .into_iter()
        .map(|f| config.join(f))
        .find(|p| p.is_file())
}

/// The user's environment as Neovim reads it, from the process environment.
pub fn from_env() -> (Option<PathBuf>, Option<PathBuf>) {
    let var = |n: &str| {
        std::env::var_os(n)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let home = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let lad = var("LOCALAPPDATA");
    let nvim = find_nvim(
        std::env::var_os("PATH").as_deref(),
        &usual_dirs(home.as_deref(), lad.as_deref()),
    );
    let appname = std::env::var("NVIM_APPNAME").ok();
    let config = config_dir(
        var("XDG_CONFIG_HOME").as_deref(),
        home.as_deref(),
        lad.as_deref(),
        appname.as_deref(),
    );
    (nvim, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_dir_follows_neovim() {
        let home = Path::new("/home/u");
        assert_eq!(
            config_dir(None, Some(home), None, None),
            if cfg!(windows) {
                None
            } else {
                Some(PathBuf::from("/home/u/.config/nvim"))
            }
        );
        assert_eq!(
            config_dir(Some(Path::new("/x")), Some(home), None, Some("lazyvim")),
            if cfg!(windows) {
                // "/x" is not absolute on Windows.
                None
            } else {
                Some(PathBuf::from("/x/lazyvim"))
            }
        );
        if cfg!(windows) {
            assert_eq!(
                config_dir(
                    None,
                    None,
                    Some(Path::new(r"C:\Users\u\AppData\Local")),
                    None
                ),
                Some(PathBuf::from(r"C:\Users\u\AppData\Local\nvim"))
            );
        }
    }

    #[test]
    fn finds_nvim_on_the_path() {
        let dir = std::env::temp_dir().join(format!("ide-nvim-locate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(EXE), b"").unwrap();
        let path = std::env::join_paths([Path::new("/nonexistent"), &dir]).unwrap();
        assert_eq!(find_nvim(Some(&path), &[]), Some(dir.join(EXE)));
        assert_eq!(
            find_nvim(None, std::slice::from_ref(&dir)),
            Some(dir.join(EXE))
        );
        assert_eq!(find_nvim(Some(OsStr::new("")), &[]), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
