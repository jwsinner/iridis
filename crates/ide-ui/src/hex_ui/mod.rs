//! Hex packages (C-11/C-12 GUI half; `crates/ide-hex/README.md` checklist, ADRs 0230–0235,
//! 0326–0327): the PACKAGES navigator (search hex.pm, installed dependencies) and the
//! package view in the editor area (detail, add form, preview, apply).
//!
//! One `HexClient` per process, created on a background thread the first time it is
//! needed (nothing of it on the startup path). Every call blocks, so every call runs on
//! the background executor. hex.pm is read in untrusted folders too (spec §9.2); editing
//! `mix.exs` waits for trust.

pub mod detail;
pub mod fetch;
pub mod remove;

use crate::design::{TypeScale as _, size};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_hex::api::{ApiError, Origin, Sort};
use ide_hex::lock::ProjectDeps;
use ide_hex::{HexClient, InstalledStatus, Provenance};

/// Debug builds only: serve hex.pm from recorded responses in this directory (the
/// `index.json` layout of `crates/ide-hex/tests/data/hex`) with no cache, for screenshots
/// and offline demos. Release builds always talk to hex.pm.
#[cfg(debug_assertions)]
const ENV_RECORDED: &str = "IRIDIS_HEX_RECORDED";

/// The process's client (blocking: call from background tasks only; the first call builds
/// the HTTP agent).
pub fn client() -> Arc<HexClient> {
    static CLIENT: OnceLock<Arc<HexClient>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            #[cfg(debug_assertions)]
            if let Some(dir) = std::env::var_os(ENV_RECORDED).filter(|v| !v.is_empty()) {
                match ide_hex::api::RecordedTransport::from_dir(std::path::Path::new(&dir)) {
                    Ok(t) => {
                        log::info!("hex: recorded responses from {}", dir.to_string_lossy());
                        return Arc::new(HexClient::with(
                            Box::new(t),
                            ide_hex::api::Cache::new(None),
                        ));
                    }
                    Err(e) => log::warn!("hex: {ENV_RECORDED}: {e}"),
                }
            }
            Arc::new(HexClient::new())
        })
        .clone()
}

/// "12 s", "4 min", "3 h", "2 days".
pub fn age_text(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        3600..=86_399 => format!("{} h", s / 3600),
        _ => format!("{} days", s / 86_400),
    }
}

/// The provenance line, and a warning line when the data is stale (checklist step 4).
pub fn provenance_lines(p: &Provenance) -> (SharedString, Option<SharedString>) {
    let age = age_text(p.age(SystemTime::now()));
    let line = format!("hex.pm · fetched {age} ago").into();
    let warn = match &p.origin {
        Origin::Stale { reason } => {
            Some(format!("Offline — showing data from {age} ago ({reason})").into())
        }
        _ => None,
    };
    (line, warn)
}

/// The installed status as the search list shows it.
pub fn status_text(s: &InstalledStatus) -> SharedString {
    match s {
        InstalledStatus::NotInstalled => "Add".into(),
        InstalledStatus::Direct { locked: Some(v) } => format!("Installed {v}").into(),
        InstalledStatus::Direct { locked: None } => "Declared (not fetched)".into(),
        InstalledStatus::Transitive { version } => format!("Locked (dependency) {version}").into(),
    }
}

fn sort_label(s: Sort) -> &'static str {
    match s {
        Sort::RecentDownloads => "by recent downloads",
        Sort::TotalDownloads => "by total downloads",
        Sort::Name => "by name",
        Sort::InsertedAt => "newest packages",
        Sort::UpdatedAt => "recently updated",
    }
}

const SORTS: [Sort; 5] = [
    Sort::RecentDownloads,
    Sort::TotalDownloads,
    Sort::Name,
    Sort::InsertedAt,
    Sort::UpdatedAt,
];

/// Typing pause before a search (hex.pm allows 100 requests a minute per address).
const DEBOUNCE: Duration = Duration::from_millis(250);

/// One result row (built when the page arrives, not per frame).
struct Row {
    name: SharedString,
    version: SharedString,
    description: SharedString,
    status: SharedString,
    installed: bool,
}

/// An installed (declared) dependency row.
struct InstalledRow {
    name: SharedString,
    /// The whole detail line (the tooltip).
    detail: SharedString,
    /// Its fields in priority order (ADR 1166): the lock ("locked 1.5.3"), then the
    /// requirement ("· ~> 1.2", without the dot when nothing is locked) and the declaring
    /// app in an umbrella ("· shop_web"), which give way whole when the row is narrow.
    lock_text: Option<SharedString>,
    requirement: Option<SharedString>,
    app_text: Option<SharedString>,
    app: String,
    locked: Option<String>,
    /// The `mix.exs` declaring it (Remove preselects it).
    mix_exs: std::path::PathBuf,
}

/// Events for the workspace.
pub enum PackagesEvent {
    /// Show this package's detail (and add form).
    Open(String),
    /// `deps/<app>` of an installed dependency.
    OpenSource(String),
    /// HexDocs of an installed dependency at its locked version.
    Docs(String, Option<String>),
    /// Remove a declared dependency (C-15): the package and the `mix.exs` of its row.
    Remove(String, std::path::PathBuf),
}

/// The PACKAGES navigator.
pub struct PackagesPanel {
    query: Entity<InputState>,
    sort: Sort,
    rows: Vec<Row>,
    page: u32,
    may_have_more: bool,
    provenance: Option<(SharedString, Option<SharedString>)>,
    error: Option<SharedString>,
    loading: bool,
    /// The newest request; older answers are dropped.
    request: u64,
    debounce: Option<Task<()>>,
    deps: Option<Arc<ProjectDeps>>,
    installed: Vec<InstalledRow>,
    _sub: Subscription,
}

impl EventEmitter<PackagesEvent> for PackagesPanel {}

impl PackagesPanel {
    /// An empty panel.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search hex.pm"));
        let sub = cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => this.schedule(cx),
            InputEvent::PressEnter { .. } => {
                this.debounce = None;
                this.search(1, cx);
            }
            _ => {}
        });
        Self {
            query,
            sort: Sort::default(),
            rows: Vec::new(),
            page: 1,
            may_have_more: false,
            provenance: None,
            error: None,
            loading: false,
            request: 0,
            debounce: None,
            deps: None,
            installed: Vec::new(),
            _sub: sub,
        }
    }

    /// Focuses the search box.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.query.update(cx, |q, cx| q.focus(window, cx));
    }

    /// The project's declared and locked dependencies (re-read on `mix.exs`/`mix.lock`
    /// changes).
    pub fn set_deps(&mut self, deps: Arc<ProjectDeps>, cx: &mut Context<Self>) {
        let mut installed = Vec::new();
        for (t, a) in &deps.targets {
            let Some(a) = a else { continue };
            for e in a.entries.iter().filter(|e| e.name.is_some()) {
                let app = e.name.clone().unwrap_or_default();
                let pkg = e.hex.clone().unwrap_or_else(|| app.clone());
                let locked = deps
                    .lock
                    .by_package(&pkg)
                    .and_then(|l| l.version().map(str::to_owned));
                let (lock_text, requirement, app_text) =
                    detail_fields(locked.as_deref(), e.requirement.as_deref(), {
                        t.app.as_deref().filter(|_| deps.targets.len() > 1)
                    });
                let mut detail = lock_text.clone().unwrap_or_default();
                for f in [&requirement, &app_text].into_iter().flatten() {
                    if !detail.is_empty() {
                        detail.push(' ');
                    }
                    detail.push_str(f);
                }
                installed.push(InstalledRow {
                    name: pkg.into(),
                    detail: detail.into(),
                    lock_text: lock_text.map(Into::into),
                    requirement: requirement.map(Into::into),
                    app_text: app_text.map(Into::into),
                    app,
                    locked,
                    mix_exs: t.mix_exs.clone(),
                });
            }
        }
        installed.sort_by(|a, b| a.name.cmp(&b.name));
        self.installed = installed;
        // Statuses of shown rows follow the new lock.
        for r in &mut self.rows {
            let s = deps.status(&r.name);
            r.installed = s != InstalledStatus::NotInstalled;
            r.status = status_text(&s);
        }
        self.deps = Some(deps);
        cx.notify();
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        // Dropping the previous timer cancels it: one request per pause at most.
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| this.search(1, cx)).ok();
        }));
    }

    fn search(&mut self, page: u32, cx: &mut Context<Self>) {
        let q = self.query.read(cx).value().trim().to_owned();
        self.request += 1;
        let id = self.request;
        if q.is_empty() {
            self.rows.clear();
            self.error = None;
            self.provenance = None;
            self.loading = false;
            cx.notify();
            return;
        }
        self.loading = true;
        self.error = None;
        cx.notify();
        let sort = self.sort;
        cx.spawn(async move |this, cx| {
            let t0 = Instant::now();
            let r = cx
                .background_executor()
                .spawn(async move { client().search(&q, page, sort) })
                .await;
            this.update(cx, |this, cx| this.searched(id, page, r, t0, cx))
                .ok();
        })
        .detach();
    }

    fn searched(
        &mut self,
        id: u64,
        page: u32,
        r: Result<ide_hex::Fetched<ide_hex::api::SearchResults>, ApiError>,
        t0: Instant,
        cx: &mut Context<Self>,
    ) {
        if id != self.request {
            return; // superseded
        }
        self.loading = false;
        match r {
            Ok(f) => {
                let t_ui = Instant::now();
                if page == 1 {
                    self.rows.clear();
                }
                for p in &f.value.packages {
                    let s = self
                        .deps
                        .as_ref()
                        .map_or(InstalledStatus::NotInstalled, |d| d.status(&p.name));
                    let version = p
                        .latest_stable_version
                        .clone()
                        .or_else(|| p.latest_version.clone())
                        .unwrap_or_default();
                    let mut description = p.meta.description.clone().unwrap_or_default();
                    if let Some(i) = description.find('\n') {
                        description.truncate(i);
                    }
                    self.rows.push(Row {
                        name: p.name.clone().into(),
                        version: version.into(),
                        description: description.into(),
                        installed: s != InstalledStatus::NotInstalled,
                        status: status_text(&s),
                    });
                }
                self.page = f.value.page;
                self.may_have_more = f.value.may_have_more;
                self.provenance = Some(provenance_lines(&f.provenance));
                let t = f.provenance.timing;
                // The `hex.search` measurement (ADR 0235): the client's own time plus
                // building the rows; the network is reported separately.
                log::info!(
                    "hex.search: {} results for {:?} (page {}), ide {:.2} ms, network {:.0} ms, \
                     total {:.0} ms",
                    f.value.packages.len(),
                    f.value.query,
                    f.value.page,
                    (t.ide + t_ui.elapsed()).as_secs_f64() * 1000.0,
                    t.network.as_secs_f64() * 1000.0,
                    t0.elapsed().as_secs_f64() * 1000.0,
                );
            }
            Err(e) => {
                self.error = Some(e.to_string().into());
                self.rows.clear();
            }
        }
        cx.notify();
    }

    fn render_row(&self, ix: usize, r: &Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover, success) = (theme.muted_foreground, theme.list_hover, theme.success);
        let name = r.name.to_string();
        div()
            .id(("hex-row", ix))
            .role(Role::ListItem)
            .aria_label(r.name.clone())
            .h(size::ROW)
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .text_ui()
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(r.name.clone()),
            )
            .child(div().flex_none().text_color(muted).child(r.version.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .child(r.description.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_small()
                    .text_color(if r.installed { success } else { muted })
                    .child(r.status.clone()),
            )
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PackagesEvent::Open(name.clone()))))
            .test_support()
            .into_any_element()
    }

    fn render_installed(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let panel_bg = crate::design::colors(cx).panel;
        if self.deps.is_none() {
            return div()
                .p_3()
                .text_ui()
                .text_color(muted)
                .child("Reading mix.exs…")
                .into_any_element();
        }
        if self.installed.is_empty() {
            return div()
                .p_3()
                .text_ui()
                .text_color(muted)
                .child("No dependencies declared. Search hex.pm above to add one.")
                .into_any_element();
        }
        let weak = cx.entity().downgrade();
        let rows = self.installed.iter().enumerate().map(|(ix, r)| {
            let (pkg, app, locked) = (r.name.to_string(), r.app.clone(), r.locked.clone());
            let open = pkg.clone();
            let (rm_pkg, rm_exs) = (pkg.clone(), r.mix_exs.clone());
            let menu = {
                let (w, pkg, app, locked, exs) = (
                    weak.clone(),
                    pkg.clone(),
                    app.clone(),
                    locked.clone(),
                    r.mix_exs.clone(),
                );
                move |menu: gpui_kit::component::menu::PopupMenu,
                      _: &mut Window,
                      _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
                    let item = |label: &'static str,
                                ev: fn(
                        &str,
                        &str,
                        &Option<String>,
                        &std::path::Path,
                    ) -> PackagesEvent| {
                        let (w, pkg, app, locked, exs) = (
                            w.clone(),
                            pkg.clone(),
                            app.clone(),
                            locked.clone(),
                            exs.clone(),
                        );
                        PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            w.update(cx, |_, cx| cx.emit(ev(&pkg, &app, &locked, &exs)))
                                .ok();
                        })
                    };
                    menu.item(item("Open Package", |p, _, _, _| {
                        PackagesEvent::Open(p.to_owned())
                    }))
                    .item(item("Open Source (deps/)", |_, a, _, _| {
                        PackagesEvent::OpenSource(a.to_owned())
                    }))
                    .item(item("Docs (HexDocs)", |p, _, l, _| {
                        PackagesEvent::Docs(p.to_owned(), l.clone())
                    }))
                    .separator()
                    .item(item("Remove Dependency…", |p, _, _, e| {
                        PackagesEvent::Remove(p.to_owned(), e.to_owned())
                    }))
                }
            };
            // The row's actions show on hover, over the end of the row, so the requirement
            // and the lock are not cut to make room for three icons nobody is pointing at
            // (VS Code's row actions; the context menu has them too).
            let detail_tip = r.detail.clone();
            div()
                .id(("hex-installed", ix))
                .group("hex-row")
                .relative()
                .h(size::ROW)
                .px_2()
                .flex()
                .items_center()
                .gap_1()
                .text_ui()
                .hover(move |s| s.bg(hover))
                .child(
                    div()
                        .id(("hex-installed-name", ix))
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .child(r.name.clone())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(PackagesEvent::Open(open.clone()))
                        })),
                )
                // The lock is kept whole; the app, then the requirement, give way whole
                // when the row is too narrow (design rule 8, ADR 1166): they sit in a
                // wrapping box after an empty first item, so a field that does not fit
                // wraps onto the clipped second line instead of being cut.
                .child(
                    div()
                        .id(("hex-installed-detail", ix))
                        .flex_1()
                        .min_w_0()
                        .h(size::ROW)
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .text_color(muted)
                        .children(
                            r.lock_text
                                .clone()
                                .map(|l| div().flex_none().whitespace_nowrap().child(l)),
                        )
                        .when(r.requirement.is_some() || r.app_text.is_some(), |d| {
                            d.child(whole_fields(
                                [r.requirement.clone(), r.app_text.clone()]
                                    .into_iter()
                                    .flatten(),
                                r.lock_text.is_some(),
                            ))
                        })
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(detail_tip.clone())
                                .build(window, cx)
                        }),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .bg(panel_bg)
                        .invisible()
                        .group_hover("hex-row", |s| s.visible())
                        .child(
                            div()
                                .h_full()
                                .flex()
                                .items_center()
                                .gap_0p5()
                                .px_1()
                                .bg(hover)
                                .child(
                                    Button::new(("hex-src", ix))
                                        .icon(IconName::FolderOpen)
                                        .ghost()
                                        .xsmall()
                                        .tooltip("Open source (deps/)")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(PackagesEvent::OpenSource(app.clone()))
                                        })),
                                )
                                .child(
                                    Button::new(("hex-docs", ix))
                                        .icon(IconName::BookOpen)
                                        .ghost()
                                        .xsmall()
                                        .tooltip("Docs (HexDocs, in the browser)")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(PackagesEvent::Docs(
                                                pkg.clone(),
                                                locked.clone(),
                                            ))
                                        })),
                                )
                                .child(
                                    Button::new(("hex-remove", ix))
                                        .icon(gpui_kit::assets::IconName::PackageMinus)
                                        .ghost()
                                        .xsmall()
                                        .tooltip("Remove dependency…")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(PackagesEvent::Remove(
                                                rm_pkg.clone(),
                                                rm_exs.clone(),
                                            ))
                                        })),
                                ),
                        ),
                )
                .context_menu(menu)
        });
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .text_small()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child("Installed"),
            )
            .children(rows)
            .into_any_element()
    }
}

impl Render for PackagesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, warning, danger, border) = (
            theme.muted_foreground,
            theme.warning,
            theme.danger,
            theme.border,
        );
        let searching = !self.query.read(cx).value().trim().is_empty();
        let weak = cx.entity().downgrade();
        let current = self.sort;
        let sort = Button::new("hex-sort")
            .label(sort_label(self.sort))
            .ghost()
            .xsmall()
            .dropdown_menu(move |mut menu, _, _| {
                for s in SORTS {
                    let w = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(sort_label(s))
                            .checked(s == current)
                            .on_click(move |_, _, cx| {
                                w.update(cx, |this, cx| {
                                    this.sort = s;
                                    this.search(1, cx);
                                })
                                .ok();
                            }),
                    );
                }
                menu
            });
        let body: AnyElement = if !searching {
            self.render_installed(cx)
        } else if let Some(err) = self.error.clone() {
            div()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .text_ui()
                .child(div().text_color(danger).child(err))
                .child(
                    Button::new("hex-retry")
                        .label("Retry")
                        .outline()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.search(1, cx))),
                )
                .into_any_element()
        } else if self.rows.is_empty() {
            div()
                .p_3()
                .text_ui()
                .text_color(muted)
                .child(if self.loading {
                    "Searching hex.pm…"
                } else {
                    "No packages found"
                })
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = (0..self.rows.len())
                .map(|i| self.render_row(i, &self.rows[i], cx))
                .collect();
            div()
                .flex()
                .flex_col()
                .children(rows)
                .when(self.may_have_more, |d| {
                    d.child(
                        div().px_2().py_1().child(
                            Button::new("hex-more")
                                .label(if self.loading {
                                    "Loading…"
                                } else {
                                    "More results"
                                })
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let next = this.page + 1;
                                    this.search(next, cx)
                                })),
                        ),
                    )
                })
                .into_any_element()
        };
        div()
            .id("packages-panel")
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        Input::new(&self.query)
                            .small()
                            .prefix(Icon::new(gpui_kit::assets::IconName::Package).small()),
                    )
                    .when(searching, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_small()
                                .text_color(muted)
                                .child(sort)
                                .when(self.loading, |d| d.child("searching…")),
                        )
                    }),
            )
            .child(
                div()
                    .id("packages-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
            .when_some(
                self.provenance.clone().filter(|_| searching),
                |d, (line, warn)| {
                    d.child(
                        div()
                            .px_2()
                            .py_1()
                            .border_t_1()
                            .border_color(border)
                            .text_small()
                            .text_color(muted)
                            .child(line)
                            .children(warn.map(|w| div().text_color(warning).child(w))),
                    )
                },
            )
    }
}

/// Fields shown whole or not at all, the last giving way first: a wrapping box, one row
/// high and clipped, whose empty first item keeps the first line, so a field that does not
/// fit wraps away instead of being cut (ADR 1166). Each field carries the space before
/// it (none before the first unless `after` another field), so it goes with the field.
fn whole_fields(fields: impl IntoIterator<Item = SharedString>, after: bool) -> Div {
    div()
        .min_w_0()
        .h(size::ROW)
        .flex()
        .flex_wrap()
        .items_center()
        .overflow_hidden()
        .child(div().h(size::ROW))
        .children(fields.into_iter().enumerate().map(|(i, f)| {
            div()
                .flex_none()
                .whitespace_nowrap()
                .when(i > 0 || after, |d| d.pl_1())
                .child(f)
        }))
}

/// An installed row's fields, in priority order: the lock, the requirement and the
/// declaring app (ADR 1166). A field after another starts with "· ".
fn detail_fields(
    locked: Option<&str>,
    requirement: Option<&str>,
    app: Option<&str>,
) -> (Option<String>, Option<String>, Option<String>) {
    let lock = locked.map(|v| format!("locked {v}"));
    let req = requirement.filter(|r| !r.is_empty()).map(|r| {
        if lock.is_some() {
            format!("· {r}")
        } else {
            r.to_owned()
        }
    });
    let app = app.map(|a| {
        if lock.is_some() || req.is_some() {
            format!("· {a}")
        } else {
            a.to_owned()
        }
    });
    (lock, req, app)
}

#[cfg(test)]
mod tests {
    use super::detail_fields;

    /// ADR 1166: the lock comes first and is never what gives way; the requirement and
    /// the umbrella app follow, each with its separator, so a dropped one takes it along.
    #[test]
    fn installed_rows_put_the_lock_first() {
        let s = |t: (Option<String>, Option<String>, Option<String>)| {
            (
                t.0.unwrap_or_default(),
                t.1.unwrap_or_default(),
                t.2.unwrap_or_default(),
            )
        };
        assert_eq!(
            s(detail_fields(Some("1.7.0"), Some("~> 1.2"), None)),
            ("locked 1.7.0".into(), "· ~> 1.2".into(), String::new())
        );
        assert_eq!(
            s(detail_fields(
                Some("1.7.0"),
                Some("~> 1.2"),
                Some("shop_web")
            )),
            (
                "locked 1.7.0".into(),
                "· ~> 1.2".into(),
                "· shop_web".into()
            )
        );
        // Not locked yet: the requirement leads, without a separator.
        assert_eq!(
            s(detail_fields(None, Some("~> 1.2"), Some("shop"))),
            (String::new(), "~> 1.2".into(), "· shop".into())
        );
        assert_eq!(
            s(detail_fields(None, None, Some("shop"))),
            (String::new(), String::new(), "shop".into())
        );
    }
}
