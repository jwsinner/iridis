//! The Phoenix view's rows (C-23; ADR 0904), built off the UI thread from the framework
//! facts, the workspace index (for where an action is defined) and Mix's output when it
//! ran. Pure data: tested without a window.

use std::path::{Path, PathBuf};

use gpui_kit::SharedString;
use ide_index::SymbolTable;
use ide_index::framework::{AssocKind, FrameworkFacts, Route, RouteKind};
use ide_mix::phoenix::{MixRoute, RepoStatus, compare};

/// A place to open: file, 0-based line and byte column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
}

/// How a route row stands against `mix phx.routes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteStatus {
    /// Mix has not run: the static view only.
    Static,
    /// Mix printed the same route.
    Confirmed,
    /// Excluded for dev by a `Mix.env()` condition (or a condition the static view could
    /// not evaluate) and Mix agrees.
    NotInDev,
    /// The static view expected it; Mix did not print it.
    OnlyStatic,
    /// Mix printed it; the static view did not see it.
    OnlyMix,
    /// Mix printed it under a library macro's path (`live_dashboard "/db"`).
    FromMacro,
    /// A library macro's call, before Mix expanded it.
    Macro,
}

/// One row of the routes table.
#[derive(Clone, Debug)]
pub struct RouteRow {
    pub verb: SharedString,
    pub path: SharedString,
    /// `ProductController` (the module's last segment), or the macro's name.
    pub handler: SharedString,
    /// The full module, for the tooltip and the filter.
    pub module: SharedString,
    /// `:index`, `[mode: :plain]`, or empty.
    pub action: SharedString,
    /// `browser, admin`.
    pub pipelines: SharedString,
    pub kind: Option<RouteKind>,
    pub status: RouteStatus,
    /// Why the static view is unsure, or the condition it sits under.
    pub note: Option<SharedString>,
    /// Where the route is written.
    pub route_at: Option<Place>,
    /// Where it dispatches to (the action, `mount/3`, the plug module).
    pub target: Option<Place>,
    /// `~p` uses that mean this path.
    pub uses: u32,
    /// Lower-case text the filter matches.
    pub haystack: String,
}

/// The routes tab.
#[derive(Clone, Debug, Default)]
pub struct RoutesModel {
    pub rows: Vec<RouteRow>,
    /// Project-relative router file(s).
    pub routers: Vec<SharedString>,
}

fn place(path: &Path, line: u32, col: u32) -> Place {
    Place {
        path: path.to_path_buf(),
        line,
        col,
    }
}

/// Where a route dispatches to, from the workspace index.
fn target(table: Option<&SymbolTable>, r: &Route) -> Option<Place> {
    let t = table?;
    let at = |c: &ide_index::Candidate| place(&t.file(c.file).path, c.line, c.col);
    match r.kind {
        RouteKind::Controller => {
            let action = r.action.as_deref()?;
            let rows = t.members(&r.module, action);
            rows.iter()
                .find(|c| c.arity_min <= 2 && 2 <= c.arity_max)
                .or(rows.first())
                .map(at)
                .or_else(|| t.module(&r.module).first().map(at))
        }
        RouteKind::Live => t
            .members(&r.module, "mount")
            .first()
            .or_else(|| t.module(&r.module).first())
            .map(at),
        RouteKind::Forward | RouteKind::Socket => t
            .members(&r.module, "call")
            .first()
            .or_else(|| t.module(&r.module).first())
            .map(at),
        RouteKind::Macro => None,
    }
}

fn rel(root: &Path, p: &Path) -> SharedString {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
        .into()
}

fn handler_of(r: &Route) -> (SharedString, SharedString) {
    match r.kind {
        RouteKind::Macro => (
            r.opts.clone().unwrap_or_default().into(),
            SharedString::default(),
        ),
        RouteKind::Forward => {
            let mut a = String::from("[");
            a.push_str(r.opts.as_deref().unwrap_or(""));
            a.push(']');
            (
                ide_index::framework::last_segment(&r.module)
                    .to_owned()
                    .into(),
                a.into(),
            )
        }
        _ => (
            ide_index::framework::last_segment(&r.module)
                .to_owned()
                .into(),
            r.action
                .as_ref()
                .map(|a| {
                    let mut s = String::from(":");
                    s.push_str(a);
                    s.into()
                })
                .unwrap_or_default(),
        ),
    }
}

fn haystack(verb: &str, path: &str, module: &str, action: &str, pipes: &str) -> String {
    let mut s = String::with_capacity(
        verb.len() + path.len() + module.len() + action.len() + pipes.len() + 4,
    );
    for part in [verb, path, module, action, pipes] {
        s.push_str(&part.to_lowercase());
        s.push(' ');
    }
    s
}

/// Builds the routes rows: the routers' rows and the endpoint's sockets, with the Mix
/// comparison when `mix` is given (rows Mix alone printed come after their macro's row, or
/// at the end).
pub fn routes(
    facts: &FrameworkFacts,
    table: Option<&SymbolTable>,
    mix: Option<&[MixRoute]>,
) -> RoutesModel {
    let root = facts.root.clone();
    let mut statics: Vec<(&Path, &Route)> = Vec::new();
    let mut routers = Vec::new();
    for (f, r) in facts.routers() {
        routers.push(rel(&root, &f.path));
        statics.extend(r.routes.iter().map(|x| (f.path.as_path(), x)));
    }
    statics.extend(
        facts
            .sockets()
            .into_iter()
            .map(|(f, s)| (f.path.as_path(), s)),
    );
    let paths: Vec<&str> = statics.iter().map(|(_, r)| r.path.as_str()).collect();
    let counts = facts.use_counts(&paths);
    let comparison = mix.map(|m| {
        let only: Vec<&Route> = statics.iter().map(|(_, r)| *r).collect();
        compare(&only, m)
    });
    let status_of = |i: usize, r: &Route| -> RouteStatus {
        let Some(c) = &comparison else {
            return if r.kind == RouteKind::Macro {
                RouteStatus::Macro
            } else {
                RouteStatus::Static
            };
        };
        if c.matched.iter().any(|&(s, _)| s == i) {
            RouteStatus::Confirmed
        } else if c.not_in_dev.contains(&i) {
            RouteStatus::NotInDev
        } else if r.kind == RouteKind::Macro {
            RouteStatus::Macro
        } else {
            RouteStatus::OnlyStatic
        }
    };
    let mut rows = Vec::with_capacity(statics.len());
    for (i, (file, r)) in statics.iter().enumerate() {
        let (handler, action) = handler_of(r);
        let pipelines: SharedString = r.pipelines.join(", ").into();
        let note = r.unsure.clone().or_else(|| match (&r.condition, r.in_dev) {
            (Some(c), Some(false)) => {
                let mut s = String::from("Not in dev: ");
                s.push_str(c);
                Some(s)
            }
            (Some(c), None) => {
                let mut s = String::from("Depends on ");
                s.push_str(c);
                Some(s)
            }
            (Some(c), Some(true)) => {
                let mut s = String::from("Under ");
                s.push_str(c);
                Some(s)
            }
            _ => None,
        });
        rows.push(RouteRow {
            haystack: haystack(&r.verb, &r.path, &r.module, &action, &pipelines),
            verb: r.verb.clone().into(),
            path: r.path.clone().into(),
            handler,
            module: r.module.clone().into(),
            action,
            pipelines,
            kind: Some(r.kind),
            status: status_of(i, r),
            note: note.map(Into::into),
            route_at: Some(place(file, r.at.line, r.at.col)),
            target: target(table, r),
            uses: counts[i],
        });
        // What Mix printed for a macro row follows it.
        if let (Some(c), Some(m)) = (&comparison, mix) {
            for &(_, mi) in c.from_macro.iter().filter(|(s, _)| *s == i) {
                rows.push(mix_row(
                    &m[mi],
                    RouteStatus::FromMacro,
                    Some(place(file, r.at.line, r.at.col)),
                    table,
                ));
            }
        }
    }
    if let (Some(c), Some(m)) = (&comparison, mix) {
        for &mi in &c.only_mix {
            rows.push(mix_row(&m[mi], RouteStatus::OnlyMix, None, table));
        }
    }
    RoutesModel { rows, routers }
}

fn mix_row(
    m: &MixRoute,
    status: RouteStatus,
    route_at: Option<Place>,
    table: Option<&SymbolTable>,
) -> RouteRow {
    let target = table.and_then(|t| {
        let at = |c: &ide_index::Candidate| place(&t.file(c.file).path, c.line, c.col);
        m.action()
            .and_then(|a| t.members(&m.module, a).first().map(at))
            .or_else(|| t.module(&m.module).first().map(at))
    });
    RouteRow {
        haystack: haystack(&m.verb, &m.path, &m.module, &m.rest, ""),
        verb: m.verb.clone().into(),
        path: m.path.clone().into(),
        handler: ide_index::framework::last_segment(&m.module)
            .to_owned()
            .into(),
        module: m.module.clone().into(),
        action: m.rest.clone().into(),
        pipelines: SharedString::default(),
        kind: None,
        status,
        note: Some(match status {
            RouteStatus::FromMacro => "Expanded by mix phx.routes".into(),
            _ => "Printed by mix phx.routes; not found in the router's source".into(),
        }),
        route_at,
        target,
        uses: 0,
    }
}

/// One schema in the list and its detail.
#[derive(Clone, Debug)]
pub struct SchemaRow {
    pub module: SharedString,
    /// Table name, or `None` for an embedded schema.
    pub source: Option<SharedString>,
    pub at: Place,
    pub fields: Vec<FieldRow>,
    pub assocs: Vec<AssocRow>,
    pub embeds: Vec<AssocRow>,
    pub changesets: Vec<(SharedString, Place)>,
    pub migrations: Vec<MigrationLink>,
    pub primary_key: Option<SharedString>,
    pub haystack: String,
}

#[derive(Clone, Debug)]
pub struct FieldRow {
    pub name: SharedString,
    pub ty: SharedString,
    /// `foreign key`, `timestamps`, options as written.
    pub note: Option<SharedString>,
    pub at: Place,
}

#[derive(Clone, Debug)]
pub struct AssocRow {
    /// `has_many`, `embeds_one` …
    pub kind: SharedString,
    pub name: SharedString,
    pub related: SharedString,
    /// The related schema is in the project (a link to it).
    pub related_known: bool,
    pub note: Option<SharedString>,
    pub at: Place,
}

#[derive(Clone, Debug)]
pub struct MigrationLink {
    pub version: u64,
    pub name: SharedString,
    pub op: SharedString,
    pub at: Place,
}

/// The schemas tab, sorted by module.
pub fn schemas(facts: &FrameworkFacts) -> Vec<SchemaRow> {
    let all = facts.schemas();
    let known: Vec<&str> = all.iter().map(|(_, s)| s.module.as_str()).collect();
    all.iter()
        .map(|(f, s)| {
            let p = |line: u32, col: u32| place(&f.path, line, col);
            let fields = s
                .fields
                .iter()
                .map(|x| FieldRow {
                    name: x.name.clone().into(),
                    ty: x.ty.clone().into(),
                    note: if x.implied {
                        Some(if x.name == "inserted_at" || x.name == "updated_at" {
                            "timestamps()".into()
                        } else {
                            "foreign key (belongs_to)".into()
                        })
                    } else {
                        x.opts.clone().map(Into::into)
                    },
                    at: p(x.at.line, x.at.col),
                })
                .collect();
            let assocs = s
                .assocs
                .iter()
                .map(|a| AssocRow {
                    kind: a.kind.label().into(),
                    name: a.name.clone().into(),
                    related: a.related.clone().into(),
                    related_known: known.contains(&a.related.as_str()),
                    note: match a.kind {
                        AssocKind::ManyToMany
                        | AssocKind::HasMany
                        | AssocKind::HasOne
                        | AssocKind::BelongsTo => a.opts.clone().map(Into::into),
                    },
                    at: p(a.at.line, a.at.col),
                })
                .collect();
            let embeds = s
                .embeds
                .iter()
                .map(|e| AssocRow {
                    kind: if e.many { "embeds_many" } else { "embeds_one" }.into(),
                    name: e.name.clone().into(),
                    related: e.module.clone().into(),
                    related_known: known.contains(&e.module.as_str()),
                    note: (!e.inline.is_empty()).then(|| {
                        let names: Vec<&str> = e.inline.iter().map(|f| f.name.as_str()).collect();
                        let mut s = String::from("inline: ");
                        s.push_str(&names.join(", "));
                        s.into()
                    }),
                    at: p(e.at.line, e.at.col),
                })
                .collect();
            let migrations = s
                .source
                .as_deref()
                .map(|t| {
                    // One row per migration: its operations on the table joined
                    // (`alter, index`), the place of the first.
                    let mut out: Vec<MigrationLink> = Vec::new();
                    for (mf, m, op) in facts.migrations_for_table(t) {
                        match out.last_mut() {
                            Some(last) if last.version == m.version => {
                                if !last.op.split(", ").any(|o| o == op.op) {
                                    let mut joined = last.op.to_string();
                                    joined.push_str(", ");
                                    joined.push_str(&op.op);
                                    last.op = joined.into();
                                }
                            }
                            _ => out.push(MigrationLink {
                                version: m.version,
                                name: m.name.clone().into(),
                                op: op.op.clone().into(),
                                at: place(&mf.path, op.at.line, op.at.col),
                            }),
                        }
                    }
                    out
                })
                .unwrap_or_default();
            let mut hay = s.module.to_lowercase();
            if let Some(t) = &s.source {
                hay.push(' ');
                hay.push_str(t);
            }
            SchemaRow {
                module: s.module.clone().into(),
                source: s.source.clone().map(Into::into),
                at: p(s.at.line, s.at.col),
                fields,
                assocs,
                embeds,
                changesets: s
                    .changesets
                    .iter()
                    .map(|(n, at)| (n.clone().into(), p(at.line, at.col)))
                    .collect(),
                migrations,
                primary_key: s.primary_key.clone().map(Into::into),
                haystack: hay,
            }
        })
        .collect()
}

/// A migration's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationState {
    /// `mix ecto.migrations` has not run (or failed).
    Unknown,
    Up,
    Down,
    /// The database has run it but there is no file.
    NoFile,
}

/// One row of the migrations table.
#[derive(Clone, Debug)]
pub struct MigrationRow {
    pub version: u64,
    pub name: SharedString,
    pub repo_dir: SharedString,
    pub state: MigrationState,
    /// `create products, authors, reviews · index reviews`.
    pub tables: SharedString,
    pub file: Option<Place>,
}

/// The migrations tab: files from the facts, status from Mix when it ran (`None`: not
/// run). Rows Mix knows without a file are added.
pub fn migrations(facts: &FrameworkFacts, status: Option<&[RepoStatus]>) -> Vec<MigrationRow> {
    let mut rows: Vec<MigrationRow> = facts
        .migrations()
        .into_iter()
        .map(|(f, m)| {
            let mut tables = String::new();
            let mut last_op = "";
            for op in &m.ops {
                if op.op != last_op {
                    if !tables.is_empty() {
                        tables.push_str(" · ");
                    }
                    tables.push_str(&op.op);
                    tables.push(' ');
                    last_op = &op.op;
                } else {
                    tables.push_str(", ");
                }
                tables.push_str(&op.table);
            }
            let state = match status {
                None => MigrationState::Unknown,
                Some(repos) => repos
                    .iter()
                    .flat_map(|r| r.migrations.iter())
                    .find(|s| s.version == m.version)
                    .map_or(MigrationState::Unknown, |s| {
                        if s.up {
                            MigrationState::Up
                        } else {
                            MigrationState::Down
                        }
                    }),
            };
            MigrationRow {
                version: m.version,
                name: m.name.clone().into(),
                repo_dir: m.repo_dir.clone().into(),
                state,
                tables: tables.into(),
                file: Some(place(&f.path, 0, 0)),
            }
        })
        .collect();
    if let Some(repos) = status {
        for s in repos.iter().flat_map(|r| r.migrations.iter()) {
            if !rows.iter().any(|r| r.version == s.version) {
                rows.push(MigrationRow {
                    version: s.version,
                    name: if s.file_missing {
                        SharedString::from("(no file)")
                    } else {
                        s.name.clone().into()
                    },
                    repo_dir: SharedString::default(),
                    state: if s.file_missing {
                        MigrationState::NoFile
                    } else if s.up {
                        MigrationState::Up
                    } else {
                        MigrationState::Down
                    },
                    tables: SharedString::default(),
                    file: None,
                });
            }
        }
    }
    rows.sort_by_key(|r| r.version);
    rows
}

/// A version's display (`2026-12-01 00:00:00` for a timestamp, else as is).
pub fn version_label(v: u64) -> String {
    let s = v.to_string();
    if s.len() == 14 {
        format!(
            "{}-{}-{} {}:{}:{}",
            &s[0..4],
            &s[4..6],
            &s[6..8],
            &s[8..10],
            &s[10..12],
            &s[12..14]
        )
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_index::framework::FrameworkFacts;

    fn facts() -> FrameworkFacts {
        let root = Path::new("/p");
        FrameworkFacts::from_sources(
            root,
            &[
                (
                    root.join("lib/web/router.ex"),
                    "defmodule Web.Router do\n  use Phoenix.Router\n  scope \"/\", Web do\n    pipe_through :browser\n    get \"/\", PageController, :home\n    resources \"/posts\", PostController, only: [:show]\n    live_dashboard \"/dash\"\n  end\nend\n",
                ),
                (
                    root.join("lib/web/page.ex"),
                    "defmodule Web.Page do\n  def x, do: ~p\"/posts/#{1}\"\nend\n",
                ),
                (
                    root.join("lib/app/post.ex"),
                    "defmodule App.Post do\n  use Ecto.Schema\n  schema \"posts\" do\n    field :title, :string\n    belongs_to :user, App.User\n    timestamps()\n  end\n  def changeset(p, a), do: p\nend\n",
                ),
                (
                    root.join("priv/repo/migrations/20260101000000_create_posts.exs"),
                    "defmodule App.Repo.Migrations.CreatePosts do\n  use Ecto.Migration\n  def change do\n    create table(:posts) do\n      add :title, :string\n    end\n  end\nend\n",
                ),
            ],
        )
    }

    #[test]
    fn route_rows_count_uses_and_take_mix_status() {
        let f = facts();
        let m = routes(&f, None, None);
        assert_eq!(m.rows.len(), 3);
        assert_eq!(m.rows[0].status, RouteStatus::Static);
        assert_eq!(m.rows[1].path.as_ref(), "/posts/:id");
        assert_eq!(m.rows[1].uses, 1);
        assert_eq!(m.rows[2].status, RouteStatus::Macro);
        let mix = ide_mix::phoenix::parse_routes(
            "  GET  /  Web.PageController :home\n  GET  /posts/:id  Web.PostController :show\n  GET  /dash  Phoenix.LiveDashboard.PageLive :home\n  GET  /other  Web.X :y\n",
        );
        let m = routes(&f, None, Some(&mix));
        let st: Vec<RouteStatus> = m.rows.iter().map(|r| r.status).collect();
        assert_eq!(
            st,
            [
                RouteStatus::Confirmed,
                RouteStatus::Confirmed,
                RouteStatus::Macro,
                RouteStatus::FromMacro,
                RouteStatus::OnlyMix
            ]
        );
    }

    #[test]
    fn schemas_link_their_migrations_and_migrations_take_status() {
        let f = facts();
        let s = schemas(&f);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].fields.len(), 4);
        assert_eq!(s[0].changesets.len(), 1);
        assert_eq!(s[0].migrations.len(), 1);
        assert_eq!(s[0].migrations[0].op.as_ref(), "create");
        let rows = migrations(&f, None);
        assert_eq!(rows[0].state, MigrationState::Unknown);
        assert_eq!(rows[0].tables.as_ref(), "create posts");
        let st = ide_mix::phoenix::parse_migrations(
            "Repo: App.Repo\n  up  20260101000000  create_posts\n  up  20250101000000  ** FILE NOT FOUND **\n",
        );
        let rows = migrations(&f, Some(&st));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].state, MigrationState::NoFile);
        assert_eq!(rows[1].state, MigrationState::Up);
        assert_eq!(version_label(20260101000000), "2026-01-01 00:00:00");
    }
}
