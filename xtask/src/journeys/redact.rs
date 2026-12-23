//! Redaction (spec §9.2: no secrets in crash reports, saved run configs, logs or
//! telemetry; F-03a; ADR 0624): unique canary values seeded where secrets live in real
//! projects (the environment the IDE inherits and passes on, `config/*.secret.exs`, a
//! `.env` file), then every file the IDE wrote (its data directory: logs, session, trust
//! store, settings, run configurations, caches, recovery snapshots of files that never
//! held a canary; its stderr log; its trace) is scanned for them.

use std::path::{Path, PathBuf};

use crate::util::Res;

/// The canaries of one harness run.
pub struct Canaries {
    tag: String,
}

/// Environment variables that commonly hold secrets, each seeded with a canary.
const ENV_NAMES: &[&str] = &[
    "SECRET_KEY_BASE",
    "DATABASE_URL",
    "AWS_SECRET_ACCESS_KEY",
    "GITHUB_TOKEN",
    "HEX_API_KEY",
    "STRIPE_SECRET_KEY",
];

impl Canaries {
    pub fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        Self {
            tag: format!(
                "F03ACANARY{:x}{:x}",
                std::process::id(),
                nanos & 0xffff_ffff
            ),
        }
    }

    /// The canary for slot `name`.
    pub fn value(&self, name: &str) -> String {
        format!("{}{}", self.tag, name.replace('_', ""))
    }

    /// The prefix every canary shares (what the scan looks for).
    pub fn needle(&self) -> &str {
        &self.tag
    }

    /// The seeded environment.
    pub fn env(&self) -> Vec<(String, String)> {
        ENV_NAMES
            .iter()
            .map(|n| {
                let v = if *n == "DATABASE_URL" {
                    format!("ecto://postgres:{}@localhost/app_dev", self.value(n))
                } else {
                    self.value(n)
                };
                ((*n).to_owned(), v)
            })
            .collect()
    }

    /// Seeds a project: `config/dev.secret.exs` (when `config/` exists) and `.env`.
    pub fn seed_project(&self, project: &Path) -> Res<()> {
        let env = format!(
            "export SECRET_KEY_BASE={}\nexport DATABASE_PASSWORD={}\n",
            self.value("dotenv"),
            self.value("dotenvdb")
        );
        std::fs::write(project.join(".env"), env).map_err(|e| e.to_string())?;
        let config = project.join("config");
        if config.is_dir() {
            let text = format!(
                "import Config\n\n# Seeded by the F-03a redaction check.\nconfig :f03a, api_token: \"{}\"\n",
                self.value("configsecret")
            );
            std::fs::write(config.join("dev.secret.exs"), text).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Files under `dirs` (recursively) that contain a canary, with the first hit's line.
    pub fn scan(&self, dirs: &[PathBuf]) -> Vec<String> {
        let mut hits = Vec::new();
        for d in dirs {
            scan_dir(d, self.needle().as_bytes(), &mut hits);
        }
        hits
    }
}

fn scan_dir(dir: &Path, needle: &[u8], hits: &mut Vec<String>) {
    if dir.is_file() {
        scan_file(dir, needle, hits);
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            // The generators' scratch mirror is a working copy of the project (ADR 0510):
            // it holds the project's own `.env` and `config/*.secret.exs` like the project
            // does, so it is not scanned (ADR 0624; never bundled in diagnostics).
            Ok(t) if t.is_dir() && is_generator_mirror(&p) => {}
            Ok(t) if t.is_dir() => scan_dir(&p, needle, hits),
            Ok(t) if t.is_file() => scan_file(&p, needle, hits),
            _ => {}
        }
    }
}

/// `<cache>/generators/<folder>-<hash>/w`: the mirror's working tree.
fn is_generator_mirror(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n == "w")
        && p.parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|n| n == "generators")
}

fn scan_file(p: &Path, needle: &[u8], hits: &mut Vec<String>) {
    let Ok(bytes) = std::fs::read(p) else { return };
    if let Some(i) = bytes.windows(needle.len()).position(|w| w == needle) {
        let start = bytes[..i]
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |s| s + 1);
        let end = bytes[i..]
            .iter()
            .position(|b| *b == b'\n')
            .map_or(bytes.len(), |e| i + e);
        let line = String::from_utf8_lossy(&bytes[start..end.min(start + 300)]);
        hits.push(format!("{}: {}", p.display(), line.trim()));
    }
}

#[cfg(test)]
mod tests {
    use super::Canaries;

    #[test]
    fn the_scan_finds_a_canary_in_nested_files_only_where_it_is() {
        let dir = std::env::temp_dir().join(format!("f03a-redact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        let c = Canaries::new();
        let v = c.value("GITHUB_TOKEN");
        assert!(v.contains(c.needle()));
        std::fs::write(dir.join("clean.log"), "nothing to see").unwrap();
        std::fs::write(dir.join("a/b/leak.log"), format!("token={v}\n")).unwrap();
        let mirror = dir.join("cache/generators/app-1f/w/app");
        std::fs::create_dir_all(&mirror).unwrap();
        std::fs::write(mirror.join(".env"), format!("SECRET={v}\n")).unwrap();
        let hits = c.scan(std::slice::from_ref(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].contains("leak.log"));
        assert!(c.env().iter().all(|(_, v)| v.contains(c.needle())));
    }
}
