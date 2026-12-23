//! Phoenix and Ecto commands (C-23; ADRs 0898–0901, 0906): the jobs behind the routes
//! explorer and the migrations panel, parsers for their output, and the comparison of the
//! static routes with `mix phx.routes`.
//!
//! Every job goes through the job queue, so an untrusted project runs none of them (G9).
//! The migration commands always run with `MIX_ENV=dev` (the panel is dev only), and the
//! UI shows [`MigrationCommand::display`] before running one.

use std::path::{Path, PathBuf};

use ide_index::framework::{Route, RouteKind};

use crate::jobs::{JobKind, JobRequest};

/// Stdout kept for `mix phx.routes` and `mix ecto.migrations` (a 2,000-route router is
/// ~200 KiB).
pub const STDOUT_CAP: usize = 4 * 1024 * 1024;

/// The job that prints the routes: `mix phx.routes` in `dir` (the router's Mix project),
/// dev environment.
pub fn routes_request(root: &Path, dir: &Path) -> JobRequest {
    let mut r = JobRequest::new(JobKind::Task("phx.routes".into()), root)
        .mix_env("dev")
        .separate_streams(STDOUT_CAP);
    if dir != root {
        r = r.cwd(dir.to_path_buf());
    }
    r
}

/// A migration command the panel offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MigrationCommand {
    /// `mix ecto.migrations`: status only, changes nothing.
    Status,
    /// `mix ecto.migrate`: runs every pending migration.
    Migrate,
    /// `mix ecto.rollback --step 1`: reverts the last migration run.
    RollbackOne,
}

impl MigrationCommand {
    /// The Mix task.
    pub fn task(&self) -> &'static str {
        match self {
            MigrationCommand::Status => "ecto.migrations",
            MigrationCommand::Migrate => "ecto.migrate",
            MigrationCommand::RollbackOne => "ecto.rollback",
        }
    }

    /// Arguments after the task.
    pub fn args(&self) -> &'static [&'static str] {
        match self {
            MigrationCommand::RollbackOne => &["--step", "1"],
            _ => &[],
        }
    }

    /// True if it changes the database (it needs a confirmation).
    pub fn changes_database(&self) -> bool {
        !matches!(self, MigrationCommand::Status)
    }

    /// The exact command, as shown before it runs: `MIX_ENV=dev mix ecto.rollback --step 1`.
    pub fn display(&self) -> String {
        let mut s = String::from("MIX_ENV=dev mix ");
        s.push_str(self.task());
        for a in self.args() {
            s.push(' ');
            s.push_str(a);
        }
        s
    }

    /// The job, in `dir` (the repo's Mix project).
    pub fn request(&self, root: &Path, dir: &Path) -> JobRequest {
        let mut r = JobRequest::new(JobKind::Task(self.task().into()), root)
            .args(self.args().iter().copied())
            .mix_env("dev")
            .separate_streams(STDOUT_CAP);
        if dir != root {
            r = r.cwd(dir.to_path_buf());
        }
        r
    }
}

/// One line of `mix phx.routes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixRoute {
    /// The helper column (`product_path`), when the router has helpers.
    pub helper: Option<String>,
    /// `GET`, `*`, `WS`.
    pub verb: String,
    /// The route's path.
    pub path: String,
    /// The module of the label (`ShopWeb.ProductController`).
    pub module: String,
    /// The rest of the label (`:index`, `[mode: :plain]`, empty for sockets).
    pub rest: String,
}

impl MixRoute {
    /// The action name if the label ends in an atom (`:index` → `index`).
    pub fn action(&self) -> Option<&str> {
        let r = self.rest.trim();
        r.strip_prefix(':')
            .filter(|a| !a.is_empty() && !a.contains(' '))
    }
}

fn is_verb(s: &str) -> bool {
    s == "*" || (!s.is_empty() && s.bytes().all(|b| b.is_ascii_uppercase()))
}

/// Parses `mix phx.routes` stdout. Lines that are not routes (`Compiling 3 files`,
/// warnings) are skipped.
pub fn parse_routes(stdout: &str) -> Vec<MixRoute> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let toks: Vec<&str> = line.split_whitespace().collect();
        if toks.len() < 3 {
            continue;
        }
        let (helper, rest) = if is_verb(toks[0]) && toks[1].starts_with('/') {
            (None, &toks[..])
        } else if toks.len() >= 4 && is_verb(toks[1]) && toks[2].starts_with('/') {
            (Some(toks[0].to_owned()), &toks[1..])
        } else {
            continue;
        };
        let module = rest[2];
        if !module.starts_with(|c: char| c.is_ascii_uppercase()) {
            continue;
        }
        out.push(MixRoute {
            helper,
            verb: rest[0].to_owned(),
            path: rest[1].to_owned(),
            module: module.to_owned(),
            rest: rest[3..].join(" "),
        });
    }
    out
}

/// Status of one migration from `mix ecto.migrations`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationStatus {
    /// `up` (run) or not.
    pub up: bool,
    /// Migration ID.
    pub version: u64,
    /// The name column; `** FILE NOT FOUND **` when the file is gone.
    pub name: String,
    /// The database knows the version but no file has it.
    pub file_missing: bool,
}

/// One repo's block of `mix ecto.migrations`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoStatus {
    /// `Shop.Repo`.
    pub repo: String,
    /// Rows, as printed (by version).
    pub migrations: Vec<MigrationStatus>,
}

/// Parses `mix ecto.migrations` stdout.
pub fn parse_migrations(stdout: &str) -> Vec<RepoStatus> {
    let mut out: Vec<RepoStatus> = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        if let Some(repo) = t.strip_prefix("Repo: ") {
            out.push(RepoStatus {
                repo: repo.trim().to_owned(),
                migrations: Vec::new(),
            });
            continue;
        }
        let Some((status, after)) = t.split_once(char::is_whitespace) else {
            continue;
        };
        let up = match status {
            "up" => true,
            "down" => false,
            _ => continue,
        };
        let after = after.trim_start();
        let (ver, name) = match after.split_once(char::is_whitespace) {
            Some((v, n)) => (v, n.trim()),
            None => (after, ""),
        };
        let Ok(version) = ver.parse::<u64>() else {
            continue;
        };
        let Some(repo) = out.last_mut() else {
            continue;
        };
        repo.migrations.push(MigrationStatus {
            up,
            version,
            name: name.to_owned(),
            file_missing: name.contains("FILE NOT FOUND"),
        });
    }
    out
}

/// Why `mix ecto.migrations` gave no status, in plain words, from its output.
pub fn migrations_failure(output: &str) -> Option<&'static str> {
    if output.contains("connection refused")
        || output.contains("ConnectionError")
        || output.contains("econnrefused")
    {
        Some("The database is not reachable. Start it, then refresh.")
    } else if output.contains("does not exist") && output.contains("database") {
        Some("The database does not exist yet. Run `mix ecto.create` in a terminal, then refresh.")
    } else if output.contains("password authentication failed") {
        Some("The database refused the configured user or password (config/dev.exs).")
    } else if output.contains("could not find Ecto repos") || output.contains("ecto_repos") {
        Some("No Ecto repo is configured (`config :app, ecto_repos: [...]`).")
    } else {
        None
    }
}

/// How a static route and `mix phx.routes` agree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comparison {
    /// (static index, mix index) pairs that agree.
    pub matched: Vec<(usize, usize)>,
    /// Static rows `mix phx.routes` did not print (and should have, for dev).
    pub only_static: Vec<usize>,
    /// Static rows excluded for dev (a `Mix.env()` condition) and absent from the output:
    /// agreement, listed so the view can say why.
    pub not_in_dev: Vec<usize>,
    /// Mix rows the static view did not predict.
    pub only_mix: Vec<usize>,
    /// Mix rows under a macro row's path (static index of the macro).
    pub from_macro: Vec<(usize, usize)>,
}

impl Comparison {
    /// True if they agree (macro expansions and dev-excluded rows are agreement).
    pub fn agrees(&self) -> bool {
        self.only_static.is_empty() && self.only_mix.is_empty()
    }
}

fn same(s: &Route, m: &MixRoute) -> bool {
    if s.verb != m.verb || s.path != m.path || s.module != m.module {
        return false;
    }
    match s.kind {
        RouteKind::Controller | RouteKind::Live => s.action.as_deref() == m.action(),
        _ => true,
    }
}

/// Compares the static routes (routers' rows then sockets, in order) with `mix phx.routes`.
pub fn compare(statics: &[&Route], mix: &[MixRoute]) -> Comparison {
    let mut c = Comparison::default();
    let mut used = vec![false; mix.len()];
    for (si, s) in statics.iter().enumerate() {
        if s.kind == RouteKind::Macro {
            continue;
        }
        let hit = mix
            .iter()
            .enumerate()
            .position(|(mi, m)| !used[mi] && same(s, m));
        match hit {
            Some(mi) => {
                used[mi] = true;
                c.matched.push((si, mi));
            }
            None if s.in_dev == Some(false) => c.not_in_dev.push(si),
            None if s.in_dev.is_none() => c.not_in_dev.push(si),
            None => c.only_static.push(si),
        }
    }
    for (mi, m) in mix.iter().enumerate() {
        if used[mi] {
            continue;
        }
        let macro_row = statics.iter().enumerate().find(|(_, s)| {
            s.kind == RouteKind::Macro
                && (m.path == s.path
                    || m.path
                        .strip_prefix(s.path.trim_end_matches('/'))
                        .is_some_and(|r| r.starts_with('/')))
        });
        match macro_row {
            Some((si, _)) => c.from_macro.push((si, mi)),
            None => c.only_mix.push(mi),
        }
    }
    c
}

/// The Mix project directory a file belongs to: the nearest ancestor with a `mix.exs`,
/// up to `root`.
pub fn project_dir(root: &Path, file: &Path) -> PathBuf {
    let mut d = file.parent();
    while let Some(dir) = d {
        if dir.join("mix.exs").is_file() {
            return dir.to_path_buf();
        }
        if dir == root {
            break;
        }
        d = dir.parent();
    }
    root.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_routes_with_and_without_helpers() {
        let out = "Compiling 1 file (.ex)\n  GET     /                      ShopWeb.PageController :home\n  *       /health                ShopWeb.HealthPlug [mode: :plain]\n  WS      /live/websocket        Phoenix.LiveView.Socket\n  page_path  GET  /pages/:id  ShopWeb.PageController :show\n";
        let r = parse_routes(out);
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].action(), Some("home"));
        assert_eq!(r[1].rest, "[mode: :plain]");
        assert_eq!(r[1].action(), None);
        assert_eq!(r[2].rest, "");
        assert_eq!(r[3].helper.as_deref(), Some("page_path"));
        assert_eq!(r[3].path, "/pages/:id");
    }

    #[test]
    fn parses_migration_status() {
        let out = "\nRepo: Shop.Repo\n\n  Status    Migration ID    Migration Name\n--------------------------------------------------\n  up        20261201000000  create_products_and_reviews\n  down      20261203000000  add_sku_to_products\n  up        20261101000000  ** FILE NOT FOUND **\n";
        let r = parse_migrations(out);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].repo, "Shop.Repo");
        assert_eq!(r[0].migrations.len(), 3);
        assert!(r[0].migrations[0].up);
        assert!(!r[0].migrations[1].up);
        assert_eq!(r[0].migrations[1].name, "add_sku_to_products");
        assert!(r[0].migrations[2].file_missing);
    }

    #[test]
    fn commands_show_exactly_what_runs() {
        assert_eq!(
            MigrationCommand::RollbackOne.display(),
            "MIX_ENV=dev mix ecto.rollback --step 1"
        );
        assert_eq!(
            MigrationCommand::Migrate.display(),
            "MIX_ENV=dev mix ecto.migrate"
        );
        assert!(!MigrationCommand::Status.changes_database());
        assert!(MigrationCommand::RollbackOne.changes_database());
    }

    #[test]
    fn explains_a_database_that_is_down() {
        assert!(
            migrations_failure("tcp connect (127.0.0.1:5432): connection refused - :econnrefused")
                .is_some()
        );
        assert_eq!(migrations_failure("all good"), None);
    }
}
