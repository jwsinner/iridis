//! The Phoenix view (C-23; ADRs 0902, 0903): Routes, Schemas and Migrations tabs in the
//! editor area.
//!
//! The view holds rows the workspace built off the UI thread ([`super::model`]) and only
//! filters and draws them: the routes and migrations tables are uniform lists (only the
//! visible rows are laid out), the filter is a lower-case substring test over a prepared
//! haystack. Everything that runs Mix is an event the workspace handles ([`PhoenixEvent`]),
//! so trust, the job queue and the confirmation stay in one place.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_index::framework::{Adapters, RouteKind};
use ide_mix::phoenix::MigrationCommand;

use super::model::{
    MigrationRow, MigrationState, Place, RouteRow, RouteStatus, RoutesModel, SchemaRow,
    version_label,
};
use crate::design::ui::Tone;
use crate::design::{self, Palette, TypeScale as _, icon, radius, size, space, ui};

type Lucide = gpui_kit::assets::IconName;

/// Column widths of the routes table.
const VERB_W: Pixels = px(68.);
const PIPES_W: Pixels = px(150.);
const USES_W: Pixels = px(52.);
const STATUS_W: Pixels = px(28.);
/// The migrations table's status, version and repo columns.
const STATE_W: Pixels = px(84.);
const VERSION_W: Pixels = px(150.);
/// The schema list's width and the filter's.
const LIST_W: Pixels = px(280.);
const FILTER_W: Pixels = px(260.);
/// A field row's name and type columns.
const FIELD_W: Pixels = px(200.);
const TYPE_W: Pixels = px(220.);
/// A table row: a little taller than a tree row, for the mono path and the badges.
const ROW_H: Pixels = px(26.);

actions!(
    phoenix_view,
    [
        ClosePhoenix,
        PhoenixUp,
        PhoenixDown,
        PhoenixOpen,
        PhoenixFilter
    ]
);

const CONTEXT: &str = "PhoenixView";

/// Escape closes; Up, Down and Enter move through and open rows; Ctrl/Cmd+F filters.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", ClosePhoenix, Some(CONTEXT)),
        KeyBinding::new("up", PhoenixUp, Some(CONTEXT)),
        KeyBinding::new("down", PhoenixDown, Some(CONTEXT)),
        KeyBinding::new("enter", PhoenixOpen, Some(CONTEXT)),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-f"
            } else {
                "ctrl-f"
            },
            PhoenixFilter,
            Some(CONTEXT),
        ),
    ]);
}

/// The tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Routes,
    Schemas,
    Migrations,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Routes => "Routes",
            Tab::Schemas => "Schemas",
            Tab::Migrations => "Migrations",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// What the view asks the workspace for.
pub enum PhoenixEvent {
    /// Back to the editors.
    Close,
    /// Open a file at a line.
    Open(Place),
    /// List the `~p` uses of a route's path (REFERENCES).
    FindUses(SharedString),
    /// Run `mix phx.routes` and compare.
    CheckRoutes,
    /// Run a migration command (the workspace confirms the ones that change the database).
    Migration(MigrationCommand),
    /// Generate's migration form (C-17).
    NewMigration,
    /// Trust the folder (the banner's button).
    Trust,
}

/// A Mix check's state, as the tab's toolbar shows it.
#[derive(Clone, Debug, Default)]
pub enum MixState {
    /// Not run since the folder opened.
    #[default]
    NotRun,
    /// Running (the command shown).
    Running(SharedString),
    /// Done and in agreement / done with a difference, with the summary.
    Agrees(SharedString),
    Differs(SharedString),
    /// It could not run or failed: why.
    Failed(SharedString),
}

/// See the module docs.
pub struct PhoenixView {
    focus: FocusHandle,
    tab: Tab,
    root: PathBuf,
    adapters: Adapters,
    /// The facts were built at least once.
    built: bool,
    trusted: bool,
    /// Why Mix cannot run now (untrusted, no toolchain).
    blocked: Option<SharedString>,
    filter: Entity<InputState>,
    query: String,
    routes: Arc<RoutesModel>,
    schemas: Arc<Vec<SchemaRow>>,
    migrations: Arc<Vec<MigrationRow>>,
    /// Filtered row indices of the routes and schemas.
    shown_routes: Vec<usize>,
    shown_schemas: Vec<usize>,
    /// Selection per tab (an index into the shown rows; migrations: into the rows).
    selected: [usize; 3],
    routes_scroll: UniformListScrollHandle,
    migrations_scroll: UniformListScrollHandle,
    schema_list: ScrollHandle,
    routes_mix: MixState,
    migrations_mix: MixState,
    _sub: Subscription,
}

impl EventEmitter<PhoenixEvent> for PhoenixView {}

impl Focusable for PhoenixView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PhoenixView {
    /// The view as the journey probe reports it (ADR 0950): the tab, the filter, the shown
    /// routes (verb, path, handler, action), schemas and migrations, the Mix lines and why
    /// Mix cannot run.
    pub fn journey_json(&self) -> serde_json::Value {
        let mix = |m: &MixState| format!("{m:?}");
        let routes: Vec<serde_json::Value> = self
            .shown_routes
            .iter()
            .filter_map(|i| self.routes.rows.get(*i))
            .take(64)
            .map(|r| {
                serde_json::json!({
                    "verb": r.verb.as_ref(),
                    "path": r.path.as_ref(),
                    "handler": r.handler.as_ref(),
                    "action": r.action.as_ref(),
                })
            })
            .collect();
        let schemas: Vec<&str> = self
            .shown_schemas
            .iter()
            .filter_map(|i| self.schemas.get(*i))
            .map(|s| s.module.as_ref())
            .collect();
        let migrations: Vec<serde_json::Value> = self
            .migrations
            .iter()
            .map(|m| serde_json::json!({ "name": m.name.as_ref(), "state": format!("{:?}", m.state) }))
            .collect();
        serde_json::json!({
            "tab": format!("{:?}", self.tab),
            "query": self.query,
            "trusted": self.trusted,
            "blocked": self.blocked.as_ref().map(|b| b.as_ref()),
            "routes": routes,
            "routes_total": self.routes.rows.len(),
            "schemas": schemas,
            "migrations": migrations,
            "routes_mix": mix(&self.routes_mix),
            "migrations_mix": mix(&self.migrations_mix),
        })
    }
}

impl PhoenixView {
    /// An empty view; the workspace fills it with [`PhoenixView::set_models`].
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let sub = cx.subscribe_in(&filter, window, |this, input, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                this.query = input.read(cx).value().trim().to_lowercase();
                this.refilter();
                cx.notify();
            }
        });
        Self {
            focus: cx.focus_handle(),
            tab: Tab::Routes,
            root,
            adapters: Adapters::default(),
            built: false,
            trusted: false,
            blocked: None,
            filter,
            query: String::new(),
            routes: Arc::default(),
            schemas: Arc::default(),
            migrations: Arc::default(),
            shown_routes: Vec::new(),
            shown_schemas: Vec::new(),
            selected: [0; 3],
            routes_scroll: UniformListScrollHandle::new(),
            migrations_scroll: UniformListScrollHandle::new(),
            schema_list: ScrollHandle::new(),
            routes_mix: MixState::NotRun,
            migrations_mix: MixState::NotRun,
            _sub: sub,
        }
    }

    /// Shows a tab.
    pub fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            cx.notify();
        }
    }

    /// New rows (one build of the facts or one Mix result).
    pub fn set_models(
        &mut self,
        adapters: Adapters,
        routes: Arc<RoutesModel>,
        schemas: Arc<Vec<SchemaRow>>,
        migrations: Arc<Vec<MigrationRow>>,
        cx: &mut Context<Self>,
    ) {
        self.adapters = adapters;
        self.built = true;
        self.routes = routes;
        self.schemas = schemas;
        self.migrations = migrations;
        self.refilter();
        cx.notify();
    }

    /// Trust and whether Mix can run.
    pub fn set_trust(
        &mut self,
        trusted: bool,
        blocked: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if self.trusted != trusted || self.blocked != blocked {
            self.trusted = trusted;
            self.blocked = blocked;
            cx.notify();
        }
    }

    /// The routes check's state.
    pub fn set_routes_mix(&mut self, s: MixState, cx: &mut Context<Self>) {
        self.routes_mix = s;
        cx.notify();
    }

    /// The migration commands' state.
    pub fn set_migrations_mix(&mut self, s: MixState, cx: &mut Context<Self>) {
        self.migrations_mix = s;
        cx.notify();
    }

    /// A migration command is running.
    pub fn migrations_busy(&self) -> bool {
        matches!(self.migrations_mix, MixState::Running(_))
    }

    fn refilter(&mut self) {
        let q = self.query.as_str();
        self.shown_routes = (0..self.routes.rows.len())
            .filter(|&i| q.is_empty() || self.routes.rows[i].haystack.contains(q))
            .collect();
        self.shown_schemas = (0..self.schemas.len())
            .filter(|&i| q.is_empty() || self.schemas[i].haystack.contains(q))
            .collect();
        let lens = [
            self.shown_routes.len(),
            self.shown_schemas.len(),
            self.migrations.len(),
        ];
        for (s, n) in self.selected.iter_mut().zip(lens) {
            *s = (*s).min(n.saturating_sub(1));
        }
    }

    fn rows_in(&self, tab: Tab) -> usize {
        match tab {
            Tab::Routes => self.shown_routes.len(),
            Tab::Schemas => self.shown_schemas.len(),
            Tab::Migrations => self.migrations.len(),
        }
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        let n = self.rows_in(self.tab);
        if n == 0 {
            return;
        }
        let i = i.min(n - 1);
        self.selected[self.tab.index()] = i;
        match self.tab {
            Tab::Routes => self
                .routes_scroll
                .scroll_to_item(i, ScrollStrategy::Nearest),
            Tab::Migrations => self
                .migrations_scroll
                .scroll_to_item(i, ScrollStrategy::Nearest),
            Tab::Schemas => self.schema_list.scroll_to_item(i),
        }
        cx.notify();
    }

    /// Selects a schema by module (the demo driver).
    pub fn select_schema(&mut self, module: &str, cx: &mut Context<Self>) {
        if let Some(vi) = self
            .shown_schemas
            .iter()
            .position(|&i| self.schemas[i].module.as_ref() == module)
        {
            self.tab = Tab::Schemas;
            self.select(vi, cx);
        }
    }

    fn selected_route(&self) -> Option<&RouteRow> {
        let i = *self.shown_routes.get(self.selected[0])?;
        self.routes.rows.get(i)
    }

    fn selected_schema(&self) -> Option<&SchemaRow> {
        let i = *self.shown_schemas.get(self.selected[1])?;
        self.schemas.get(i)
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        let place = match self.tab {
            Tab::Routes => self
                .selected_route()
                .and_then(|r| r.target.clone().or_else(|| r.route_at.clone())),
            Tab::Schemas => self.selected_schema().map(|s| s.at.clone()),
            Tab::Migrations => self
                .migrations
                .get(self.selected[2])
                .and_then(|m| m.file.clone()),
        };
        if let Some(p) = place {
            cx.emit(PhoenixEvent::Open(p));
        }
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    }

    fn place_label(&self, p: &Place) -> SharedString {
        let mut s = self.rel(&p.path);
        s.push(':');
        s.push_str(&(p.line + 1).to_string());
        s.into()
    }

    // --- Header and tabs ------------------------------------------------------------------

    fn render_header(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let counts = [
            self.routes.rows.len(),
            self.schemas.len(),
            self.migrations.len(),
        ];
        let tab = |t: Tab, cx: &mut Context<Self>| {
            let on = self.tab == t;
            let n = counts[t.index()];
            div()
                .id(("phx-tab", t.index()))
                .role(Role::Tab)
                .aria_selected(on)
                .aria_label(SharedString::from(format!("{} ({n})", t.label())))
                .h_full()
                .px(space::S2)
                .flex()
                .items_center()
                .gap(space::S1_5)
                .rounded(radius::SM)
                .text_ui()
                .cursor_pointer()
                .text_color(if on { p.text } else { p.text_muted })
                .when(on, |d| d.bg(p.selected_inactive))
                .when(!on, |d| d.hover(move |s| s.bg(p.hover)))
                .child(t.label())
                .when(self.built, |d| {
                    d.child(
                        div()
                            .text_caption()
                            .text_color(p.text_subtle)
                            .child(SharedString::from(n.to_string())),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus.clone(), cx);
                    this.set_tab(t, cx)
                }))
                .test_support()
        };
        let tabs = div()
            .id("phx-tabs")
            .role(Role::TabList)
            .aria_label("Phoenix")
            .h(size::ICON_BUTTON)
            .p(space::S0_5)
            .flex()
            .items_center()
            .gap(space::S0_5)
            .rounded(radius::MD)
            .bg(p.inset)
            .child(tab(Tab::Routes, cx))
            .child(tab(Tab::Schemas, cx))
            .child(tab(Tab::Migrations, cx));
        let icon_name = match self.tab {
            Tab::Routes => Lucide::Route,
            _ => Lucide::Database,
        };
        div()
            .h(size::TOOLBAR)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S3)
            .px(space::S3)
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(Icon::new(icon_name).size(icon::MD).text_color(p.text_muted))
                    .child(div().text_title().text_color(p.text).child(
                        if self.adapters.phoenix || !self.adapters.ecto {
                            "Phoenix"
                        } else {
                            "Ecto"
                        },
                    )),
            )
            .child(tabs)
            .child(ui::spacer())
            .child(
                ui::icon_button("phx-close", IconName::Close, "Close (Escape)", cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PhoenixEvent::Close))),
            )
    }

    fn render_trust_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.trusted {
            return None;
        }
        let p = *design::colors(cx);
        Some(
            ui::banner(Tone::Warning, Lucide::ShieldAlert, cx)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_color(p.text)
                                .child("Restricted Mode: read from the source only."),
                        )
                        .child(div().text_small().text_color(p.text_muted).child(
                            "Routes, schemas, templates and migrations work as shown. Trust \
                             the folder to check the routes with mix phx.routes and to see \
                             and run migrations.",
                        )),
                )
                .child(
                    Button::new("phx-trust")
                        .label("Trust Folder…")
                        .outline()
                        .small()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PhoenixEvent::Trust))),
                ),
        )
    }

    /// The tab's toolbar: the filter, a summary, the Mix state, the tab's actions.
    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        div()
            .h(size::TAB_STRIP)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S3)
            .bg(p.panel)
            .border_b_1()
            .border_color(p.border)
            .text_ui()
    }

    fn filter_input(&self) -> Div {
        div().w(FILTER_W).flex_none().child(
            Input::new(&self.filter)
                .small()
                .cleanable(true)
                .prefix(Icon::new(IconName::Search).size(icon::SM)),
        )
    }

    fn mix_state(&self, s: &MixState, idle: &'static str, cx: &App) -> AnyElement {
        let p = *design::colors(cx);
        let line = |icon_name: Option<Lucide>, color: Hsla, text: SharedString| {
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(space::S1_5)
                .text_small()
                .text_color(color)
                .when_some(icon_name, |d, n| {
                    d.child(Icon::new(n).size(icon::SM).flex_none())
                })
                .child(div().truncate().child(text))
        };
        match s {
            MixState::NotRun => line(Some(Lucide::Info), p.text_muted, idle.into()),
            MixState::Running(cmd) => line(None, p.text_muted, {
                let mut t = String::from("Running ");
                t.push_str(cmd);
                t.push('…');
                t.into()
            })
            .child(Spinner::new().xsmall().color(p.text_muted)),
            MixState::Agrees(t) => line(Some(Lucide::CircleCheck), p.success, t.clone()),
            MixState::Differs(t) => line(Some(Lucide::TriangleAlert), p.warning, t.clone()),
            MixState::Failed(t) => line(Some(Lucide::CircleX), p.danger, t.clone()),
        }
        .into_any_element()
    }

    fn mix_button(
        &self,
        id: &'static str,
        label: &'static str,
        icon_name: Lucide,
        busy: bool,
    ) -> Button {
        let blocked = self.blocked.clone();
        Button::new(id)
            .label(label)
            .icon(Icon::new(icon_name))
            .outline()
            .small()
            .disabled(blocked.is_some() || busy)
            .when_some(blocked, |b, why| b.tooltip(why))
    }

    // --- Routes -------------------------------------------------------------------------------

    fn render_routes(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let m = &self.routes;
        let mut summary = String::new();
        let n = m.rows.len();
        summary.push_str(&n.to_string());
        summary.push_str(if n == 1 { " route" } else { " routes" });
        if let Some(r) = m.routers.first() {
            summary.push_str(" · ");
            summary.push_str(r);
            if m.routers.len() > 1 {
                summary.push_str(&format!(" and {} more", m.routers.len() - 1));
            }
        }
        if !self.query.is_empty() {
            summary.push_str(&format!(" · {} shown", self.shown_routes.len()));
        }
        let running = matches!(self.routes_mix, MixState::Running(_));
        let bar = self
            .toolbar(cx)
            .child(self.filter_input())
            .child(
                div()
                    .flex_none()
                    .text_small()
                    .text_color(p.text_muted)
                    .child(SharedString::from(summary)),
            )
            .child(div().flex_1().min_w_0().child(self.mix_state(
                &self.routes_mix,
                "Read from the source. Check with Mix to confirm.",
                cx,
            )))
            .child(
                self.mix_button(
                    "phx-check-routes",
                    "Check with mix phx.routes",
                    Lucide::Play,
                    running,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PhoenixEvent::CheckRoutes))),
            );
        if !self.adapters.phoenix {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(ui::empty_state(
                    Lucide::Route,
                    "No Phoenix Router",
                    "This project does not depend on Phoenix (mix.lock has no phoenix entry).",
                    cx,
                ))
                .into_any_element();
        }
        if n == 0 {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(bar)
                .child(ui::empty_state(
                    Lucide::Route,
                    "No Routes Found",
                    "No module in this project uses Phoenix.Router (or `use MyAppWeb, :router`).",
                    cx,
                ))
                .into_any_element();
        }
        let head = |label: &'static str| {
            div()
                .text_label()
                .text_color(p.text_muted)
                .truncate()
                .child(label)
        };
        let header = div()
            .h(size::ROW)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S3)
            .border_b_1()
            .border_color(p.border)
            .child(head("Verb").w(VERB_W).flex_none())
            .child(head("Path").flex_1().min_w_0())
            .child(head("Handler").flex_1().min_w_0())
            .child(head("Pipelines").w(PIPES_W).flex_none())
            .child(head("Uses").w(USES_W).flex_none().text_right())
            .child(div().w(STATUS_W).flex_none());
        let list = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                uniform_list(
                    "phx-routes",
                    self.shown_routes.len(),
                    cx.processor(Self::render_route_rows),
                )
                .size_full()
                .track_scroll(&self.routes_scroll),
            )
            .vertical_scrollbar(&self.routes_scroll);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .child(header)
            .child(list)
            .children(self.route_detail(window, cx))
            .into_any_element()
    }

    fn render_route_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let focused = self.focus.contains_focused(window, cx);
        let model = self.routes.clone();
        range
            .filter_map(|vi| {
                let r = model.rows.get(*self.shown_routes.get(vi)?)?;
                let selected = vi == self.selected[0];
                let sel = if focused {
                    p.selected
                } else {
                    p.selected_inactive
                };
                let kind_icon = match r.kind {
                    Some(RouteKind::Live) => Some((Lucide::Zap, "LiveView")),
                    Some(RouteKind::Forward) => Some((Lucide::ArrowRight, "Forward to a plug")),
                    Some(RouteKind::Socket) => Some((Lucide::Unplug, "Endpoint socket")),
                    Some(RouteKind::Macro) => Some((Lucide::Braces, "Library macro")),
                    _ => None,
                };
                let path = r.path.clone();
                let uses = r.uses;
                let mut label = String::new();
                label.push_str(&r.verb);
                label.push(' ');
                label.push_str(&r.path);
                label.push_str(", ");
                label.push_str(&r.module);
                label.push(' ');
                label.push_str(&r.action);
                Some(
                    div()
                        .id(("phx-route", vi))
                        .w_full()
                        .role(Role::Row)
                        .aria_label(SharedString::from(label))
                        .aria_selected(selected)
                        .h(ROW_H)
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .px(space::S3)
                        .cursor_pointer()
                        .text_ui()
                        .when(selected, |d| d.bg(sel))
                        .when(!selected, |d| d.hover(move |s| s.bg(p.hover)))
                        .child(
                            div()
                                .w(VERB_W)
                                .flex_none()
                                .font_family(mono.clone())
                                .text_small()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(verb_color(&r.verb, &p))
                                .child(r.verb.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .flex()
                                .font_family(mono.clone())
                                .text_small()
                                .children(path_segments(&r.path, &p)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(space::S1)
                                .when_some(kind_icon, |d, (n, _)| {
                                    d.child(
                                        Icon::new(n)
                                            .size(icon::SM)
                                            .flex_none()
                                            .text_color(p.text_muted),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(p.text)
                                        .child(r.handler.clone()),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(mono.clone())
                                        .text_small()
                                        .text_color(p.text_muted)
                                        .child(r.action.clone()),
                                ),
                        )
                        .child(
                            div()
                                .w(PIPES_W)
                                .flex_none()
                                .truncate()
                                .text_small()
                                .text_color(p.text_muted)
                                .child(r.pipelines.clone()),
                        )
                        .child(div().w(USES_W).flex_none().flex().justify_end().when(
                            uses > 0,
                            |d| {
                                d.child(
                                    div()
                                        .id(("phx-uses", vi))
                                        .role(Role::Link)
                                        .aria_label(SharedString::from(format!("{uses} ~p uses")))
                                        .px(space::S1)
                                        .rounded(radius::XS)
                                        .text_small()
                                        .text_color(p.link)
                                        .hover(|s| s.underline())
                                        .child(SharedString::from(uses.to_string()))
                                        .tooltip(move |window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                "List the ~p uses of this path",
                                            )
                                            .build(window, cx)
                                        })
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(PhoenixEvent::FindUses(path.clone()))
                                        }))
                                        .test_support(),
                                )
                            },
                        ))
                        .child(status_icon(vi, r, &p))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus.clone(), cx);
                            this.select(vi, cx);
                            this.open_selected(cx);
                        }))
                        .test_support()
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// The selected route's detail: where it dispatches, where it is written, the note.
    fn route_detail(&self, _: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let r = self.selected_route()?.clone();
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let mut title = String::from(r.module.as_ref());
        if !r.action.is_empty() {
            title.push(' ');
            title.push_str(&r.action);
        }
        let link = |id: &'static str,
                    place: Option<Place>,
                    label: &'static str,
                    cx: &mut Context<Self>| {
            let text = place.as_ref().map(|pl| self.place_label(pl));
            div()
                .flex()
                .items_center()
                .gap(space::S1)
                .min_w_0()
                .child(div().flex_none().text_color(p.text_muted).child(label))
                .child(match (text, place) {
                    (Some(t), Some(pl)) => div()
                        .id(id)
                        .role(Role::Link)
                        .aria_label(t.clone())
                        .min_w_0()
                        .truncate()
                        .font_family(mono.clone())
                        .text_color(p.link)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child(t)
                        .on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(PhoenixEvent::Open(pl.clone()))),
                        )
                        .test_support()
                        .into_any_element(),
                    _ => div()
                        .text_color(p.text_subtle)
                        .child("not in the index")
                        .into_any_element(),
                })
        };
        let status = status_text(&r);
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(space::S1)
                .px(space::S4)
                .py(space::S2)
                .bg(p.panel)
                .border_t_1()
                .border_color(p.border)
                .text_small()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_ui()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(verb_color(&r.verb, &p))
                                .child(r.verb.clone()),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_ui()
                                .text_color(p.text)
                                .child(r.path.clone()),
                        )
                        .child(ui::spacer())
                        .when_some(status, |d, (t, tone)| d.child(ui::badge(t, tone, cx))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S4)
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .text_color(p.text)
                                .child(SharedString::from(title)),
                        )
                        .child(link(
                            "phx-detail-target",
                            r.target.clone(),
                            "Defined in",
                            cx,
                        ))
                        .child(link("phx-detail-route", r.route_at.clone(), "Route at", cx)),
                )
                .when_some(r.note.clone(), |d, note| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S1_5)
                            .text_color(p.text_muted)
                            .child(Icon::new(Lucide::Info).size(icon::SM).flex_none())
                            .child(div().truncate().child(note)),
                    )
                }),
        )
    }

    // --- Schemas ------------------------------------------------------------------------------

    fn render_schemas(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        if !self.adapters.ecto {
            return ui::empty_state(
                Lucide::Database,
                "No Ecto",
                "This project does not depend on Ecto (mix.lock has no ecto entry).",
                cx,
            )
            .into_any_element();
        }
        let n = self.schemas.len();
        let mut summary = String::new();
        summary.push_str(&n.to_string());
        summary.push_str(if n == 1 { " schema" } else { " schemas" });
        if !self.query.is_empty() {
            summary.push_str(&format!(" · {} shown", self.shown_schemas.len()));
        }
        let bar = self.toolbar(cx).child(self.filter_input()).child(
            div()
                .text_small()
                .text_color(p.text_muted)
                .child(SharedString::from(summary)),
        );
        if n == 0 {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(bar)
                .child(ui::empty_state(
                    Lucide::Database,
                    "No Schemas Found",
                    "No module in this project calls `schema` or `embedded_schema` with \
                     `use Ecto.Schema`.",
                    cx,
                ))
                .into_any_element();
        }
        let focused = self.focus.contains_focused(window, cx);
        let sel_bg = if focused {
            p.selected
        } else {
            p.selected_inactive
        };
        let rows = self.shown_schemas.iter().enumerate().map(|(vi, &i)| {
            let s = &self.schemas[i];
            let selected = vi == self.selected[1];
            let short = ide_index::framework::last_segment(&s.module).to_owned();
            let ns = s
                .module
                .strip_suffix(short.as_str())
                .unwrap_or("")
                .trim_end_matches('.')
                .to_owned();
            div()
                .id(("phx-schema", vi))
                .role(Role::ListItem)
                .aria_label(s.module.clone())
                .aria_selected(selected)
                .flex()
                .items_center()
                .gap(space::S2)
                .px(space::S2)
                .py(space::S1)
                .rounded(radius::SM)
                .cursor_pointer()
                .when(selected, |d| d.bg(sel_bg))
                .when(!selected, |d| d.hover(move |st| st.bg(p.hover)))
                .child(
                    Icon::new(if s.source.is_some() {
                        Lucide::Table
                    } else {
                        Lucide::Braces
                    })
                    .size(icon::SM)
                    .flex_none()
                    .text_color(p.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_ui()
                                .text_color(p.text)
                                .truncate()
                                .child(SharedString::from(short)),
                        )
                        .child(
                            div()
                                .text_caption()
                                .text_color(p.text_muted)
                                .truncate()
                                .child(SharedString::from(ns)),
                        ),
                )
                .child(match &s.source {
                    Some(t) => ui::badge(t.clone(), None, cx),
                    None => ui::badge("embedded", None, cx),
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus.clone(), cx);
                    this.select(vi, cx)
                }))
                .test_support()
        });
        let list = div()
            .w(LIST_W)
            .flex_none()
            .h_full()
            .bg(p.panel)
            .border_r_1()
            .border_color(p.border)
            .relative()
            .child(
                div()
                    .id("phx-schema-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.schema_list)
                    .p(space::S1_5)
                    .flex()
                    .flex_col()
                    .gap(space::S0_5)
                    .children(rows),
            )
            .vertical_scrollbar(&self.schema_list);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(list)
                    .child(self.schema_detail(cx)),
            )
            .into_any_element()
    }

    fn schema_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let Some(s) = self.selected_schema().cloned() else {
            return div().flex_1().into_any_element();
        };
        let mono = cx.theme().mono_font_family.clone();
        // A clickable line that opens a place.
        let row = |id: (&'static str, usize), place: Place, cx: &mut Context<Self>| {
            div()
                .id(id)
                .role(Role::Link)
                .min_h(ROW_H)
                .flex()
                .items_center()
                .gap(space::S3)
                .px(space::S2)
                .rounded(radius::SM)
                .cursor_pointer()
                .hover(move |st| st.bg(p.hover))
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(PhoenixEvent::Open(place.clone()))),
                )
        };
        let section = |title: &'static str, n: usize, cx: &App| {
            div()
                .flex()
                .items_center()
                .gap(space::S1_5)
                .mt(space::S4)
                .mb(space::S1)
                .child(ui::section_label(title, cx))
                .child(
                    div()
                        .text_caption()
                        .text_color(p.text_subtle)
                        .child(SharedString::from(n.to_string())),
                )
        };
        let mut body = div()
            .flex()
            .flex_col()
            .px(space::S5)
            .py(space::S4)
            .text_ui();
        // Title: module, table, primary key, open.
        let at = s.at.clone();
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(space::S2)
                .child(
                    div()
                        .text_heading()
                        .text_color(p.text)
                        .child(s.module.clone()),
                )
                .child(match &s.source {
                    Some(t) => ui::badge(SharedString::from(format!("table {t}")), None, cx),
                    None => ui::badge("embedded schema", None, cx),
                })
                .when_some(s.primary_key.clone(), |d, pk| {
                    d.child(ui::badge(
                        SharedString::from(format!("primary key {pk}")),
                        None,
                        cx,
                    ))
                })
                .child(ui::spacer())
                .child(
                    Button::new("phx-schema-open")
                        .label("Open Schema")
                        .icon(Icon::new(Lucide::ArrowRight))
                        .ghost()
                        .small()
                        .on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(PhoenixEvent::Open(at.clone()))),
                        ),
                ),
        );
        body = body.child(
            div()
                .text_small()
                .text_color(p.text_muted)
                .child(self.place_label(&s.at)),
        );
        // Fields.
        body = body.child(section("Fields", s.fields.len(), cx));
        for (i, f) in s.fields.iter().enumerate() {
            body = body.child(
                row(("phx-field", i), f.at.clone(), cx)
                    .aria_label(f.name.clone())
                    .child(
                        div()
                            .w(FIELD_W)
                            .flex_none()
                            .truncate()
                            .font_family(mono.clone())
                            .text_small()
                            .text_color(p.text)
                            .child(f.name.clone()),
                    )
                    .child(
                        div()
                            .w(TYPE_W)
                            .flex_none()
                            .truncate()
                            .font_family(mono.clone())
                            .text_small()
                            .text_color(p.accent)
                            .child(f.ty.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_small()
                            .text_color(p.text_muted)
                            .children(f.note.clone()),
                    )
                    .test_support(),
            );
        }
        // Associations and embeds.
        let assoc_rows = |title: &'static str,
                          list: &[super::model::AssocRow],
                          id: &'static str,
                          body: Div,
                          cx: &mut Context<Self>| {
            if list.is_empty() {
                return body;
            }
            let mut body = body.child(section(title, list.len(), cx));
            for (i, a) in list.iter().enumerate() {
                body = body.child(
                    row((id, i), a.at.clone(), cx)
                        .aria_label(a.name.clone())
                        .child(
                            div()
                                .w(FIELD_W)
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(space::S2)
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_small()
                                        .text_color(p.text)
                                        .child(a.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .w(TYPE_W)
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(space::S1_5)
                                .child(ui::badge(a.kind.clone(), None, cx))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_small()
                                        .text_color(if a.related_known {
                                            p.link
                                        } else {
                                            p.text_muted
                                        })
                                        .child(SharedString::from(
                                            ide_index::framework::last_segment(&a.related)
                                                .to_owned(),
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_small()
                                .text_color(p.text_muted)
                                .children(a.note.clone()),
                        )
                        .test_support(),
                );
            }
            body
        };
        body = assoc_rows("Associations", &s.assocs, "phx-assoc", body, cx);
        body = assoc_rows("Embeds", &s.embeds, "phx-embed", body, cx);
        // Changesets.
        if !s.changesets.is_empty() {
            body = body.child(section("Changesets", s.changesets.len(), cx));
            for (i, (name, at)) in s.changesets.iter().enumerate() {
                body = body.child(
                    row(("phx-changeset", i), at.clone(), cx)
                        .aria_label(name.clone())
                        .child(
                            Icon::new(Lucide::SquareFunction)
                                .size(icon::SM)
                                .flex_none()
                                .text_color(p.text_muted),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_small()
                                .text_color(p.link)
                                .child(name.clone()),
                        )
                        .child(
                            div()
                                .text_small()
                                .text_color(p.text_subtle)
                                .child(self.place_label(at)),
                        )
                        .test_support(),
                );
            }
        }
        // Migrations that touch the table.
        if let Some(t) = &s.source {
            body = body.child(section("Migrations", s.migrations.len(), cx));
            if s.migrations.is_empty() {
                body = body.child(
                    div()
                        .px(space::S2)
                        .text_small()
                        .text_color(p.text_muted)
                        .child(SharedString::from(format!(
                            "No migration in priv/*/migrations creates or alters {t}."
                        ))),
                );
            }
            for (i, m) in s.migrations.iter().enumerate() {
                body = body.child(
                    row(("phx-schema-migration", i), m.at.clone(), cx)
                        .aria_label(m.name.clone())
                        .child(
                            div()
                                .w(FIELD_W)
                                .flex_none()
                                .font_family(mono.clone())
                                .text_small()
                                .text_color(p.text_muted)
                                .child(SharedString::from(version_label(m.version))),
                        )
                        .child(
                            div()
                                .w(TYPE_W)
                                .flex_none()
                                .truncate()
                                .text_small()
                                .text_color(p.link)
                                .child(m.name.clone()),
                        )
                        .child(ui::badge(m.op.clone(), None, cx))
                        .test_support(),
                );
            }
        }
        div()
            .id("phx-schema-detail")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .bg(p.editor)
            .child(body)
            .into_any_element()
    }

    // --- Migrations ---------------------------------------------------------------------------

    fn render_migrations(&self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        if !self.adapters.ecto {
            return ui::empty_state(
                Lucide::Database,
                "No Ecto",
                "This project does not depend on Ecto (mix.lock has no ecto entry).",
                cx,
            )
            .into_any_element();
        }
        let busy = self.migrations_busy();
        let (up, down) = self
            .migrations
            .iter()
            .fold((0, 0), |(u, d), m| match m.state {
                MigrationState::Up => (u + 1, d),
                MigrationState::Down => (u, d + 1),
                _ => (u, d),
            });
        let idle = if self.trusted {
            "Status not checked yet."
        } else {
            "Status needs Mix: trust the folder."
        };
        let bar =
            self.toolbar(cx)
                .child(div().flex_1().min_w_0().child(self.mix_state(
                    &self.migrations_mix,
                    idle,
                    cx,
                )))
                .child(
                    self.mix_button(
                        "phx-migr-refresh",
                        "Refresh Status",
                        Lucide::RefreshCw,
                        busy,
                    )
                    .ghost()
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(PhoenixEvent::Migration(MigrationCommand::Status))
                    })),
                )
                .child(
                    Button::new("phx-migr-new")
                        .label("New Migration…")
                        .icon(Icon::new(IconName::Plus))
                        .ghost()
                        .small()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PhoenixEvent::NewMigration))),
                )
                .child(
                    self.mix_button("phx-migr-rollback", "Roll Back One…", Lucide::Undo2, busy)
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(PhoenixEvent::Migration(MigrationCommand::RollbackOne))
                        })),
                )
                .child({
                    let blocked = self.blocked.clone();
                    Button::new("phx-migr-migrate")
                        .label(if down > 0 {
                            format!("Migrate ({down})…")
                        } else {
                            "Migrate…".to_owned()
                        })
                        .icon(Icon::new(Lucide::ArrowUpFromLine))
                        .primary()
                        .small()
                        .disabled(blocked.is_some() || busy)
                        .when_some(blocked, |b, why| b.tooltip(why))
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(PhoenixEvent::Migration(MigrationCommand::Migrate))
                        }))
                });
        let n = self.migrations.len();
        let foot = ui::footer(cx).justify_start().child(
            div()
                .flex()
                .items_center()
                .gap(space::S1_5)
                .text_small()
                .text_color(p.text_muted)
                .child(Icon::new(Lucide::Info).size(icon::SM).flex_none())
                .child(SharedString::from(format!(
                    "{n} migration{} · {up} up · {down} down. Commands run against the dev \
                     database (MIX_ENV=dev); each is shown before it runs.",
                    if n == 1 { "" } else { "s" }
                ))),
        );
        if n == 0 {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(bar)
                .child(ui::empty_state(
                    Lucide::Database,
                    "No Migrations",
                    "Migrations live in priv/repo/migrations. New Migration… writes one.",
                    cx,
                ))
                .into_any_element();
        }
        let head = |label: &'static str| {
            div()
                .text_label()
                .text_color(p.text_muted)
                .truncate()
                .child(label)
        };
        let header = div()
            .h(size::ROW)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S3)
            .px(space::S3)
            .border_b_1()
            .border_color(p.border)
            .child(head("Status").w(STATE_W).flex_none())
            .child(head("Version").w(VERSION_W).flex_none())
            .child(head("Name").flex_1().min_w_0())
            .child(head("Changes").flex_1().min_w_0());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "phx-migrations",
                            n,
                            cx.processor(Self::render_migration_rows),
                        )
                        .size_full()
                        .track_scroll(&self.migrations_scroll),
                    )
                    .vertical_scrollbar(&self.migrations_scroll),
            )
            .child(foot)
            .into_any_element()
    }

    fn render_migration_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let focused = self.focus.contains_focused(window, cx);
        let rows = self.migrations.clone();
        range
            .filter_map(|i| {
                let m = rows.get(i)?;
                let selected = i == self.selected[2];
                let sel = if focused {
                    p.selected
                } else {
                    p.selected_inactive
                };
                let (word, tone) = match m.state {
                    MigrationState::Up => ("up", Some(Tone::Success)),
                    MigrationState::Down => ("down", Some(Tone::Warning)),
                    MigrationState::NoFile => ("no file", Some(Tone::Danger)),
                    MigrationState::Unknown => ("unknown", None),
                };
                Some(
                    div()
                        .id(("phx-migration", i))
                        .w_full()
                        .role(Role::Row)
                        .aria_label(SharedString::from(format!(
                            "{} {} {word}",
                            m.version, m.name
                        )))
                        .aria_selected(selected)
                        .h(ROW_H)
                        .flex()
                        .items_center()
                        .gap(space::S3)
                        .px(space::S3)
                        .cursor_pointer()
                        .text_ui()
                        .when(selected, |d| d.bg(sel))
                        .when(!selected, |d| d.hover(move |s| s.bg(p.hover)))
                        .child(
                            div()
                                .w(STATE_W)
                                .flex_none()
                                .flex()
                                .child(ui::badge(word, tone, cx)),
                        )
                        .child(
                            div()
                                .w(VERSION_W)
                                .flex_none()
                                .font_family(mono.clone())
                                .text_small()
                                .text_color(p.text_muted)
                                .child(SharedString::from(version_label(m.version))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(space::S1_5)
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(if m.file.is_some() {
                                            p.text
                                        } else {
                                            p.text_muted
                                        })
                                        .child(m.name.clone()),
                                )
                                // A second repo's migrations say where they live.
                                .when(
                                    !m.repo_dir.is_empty() && m.repo_dir.as_ref() != "repo",
                                    |d| d.child(ui::badge(m.repo_dir.clone(), None, cx)),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_small()
                                .text_color(p.text_muted)
                                .child(m.tables.clone()),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus.clone(), cx);
                            this.select(i, cx);
                            this.open_selected(cx);
                        }))
                        .test_support()
                        .into_any_element(),
                )
            })
            .collect()
    }
}

fn verb_color(verb: &str, p: &Palette) -> Hsla {
    match verb {
        "GET" => p.info,
        "POST" => p.success,
        "PATCH" | "PUT" => p.warning,
        "DELETE" => p.danger,
        _ => p.text_muted,
    }
}

/// The path with its parameters (`:id`, `*path`) in the accent colour.
fn path_segments(path: &str, p: &Palette) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let mut rest = path;
    while !rest.is_empty() {
        let (seg, next) = match rest[1..].find('/') {
            Some(i) => rest.split_at(i + 1),
            None => (rest, ""),
        };
        let body = seg.strip_prefix('/').unwrap_or(seg);
        let param = body.starts_with(':') || body.starts_with('*');
        out.push(
            div()
                .flex_none()
                .text_color(if param { p.accent } else { p.text })
                .child(SharedString::from(seg.to_owned()))
                .into_any_element(),
        );
        rest = next;
    }
    out
}

fn status_text(r: &RouteRow) -> Option<(SharedString, Option<Tone>)> {
    Some(match r.status {
        RouteStatus::Static => return None,
        RouteStatus::Confirmed => ("matches mix phx.routes".into(), Some(Tone::Success)),
        RouteStatus::NotInDev => ("not in dev".into(), None),
        RouteStatus::OnlyStatic => ("not printed by mix".into(), Some(Tone::Warning)),
        RouteStatus::OnlyMix => ("only in mix output".into(), Some(Tone::Warning)),
        RouteStatus::FromMacro => ("expanded by mix".into(), None),
        RouteStatus::Macro => ("library macro".into(), None),
    })
}

/// The status column: an icon with a tooltip saying what it means.
fn status_icon(id: usize, r: &RouteRow, p: &Palette) -> AnyElement {
    let (icon_name, color, tip): (Option<Lucide>, Hsla, &'static str) = match r.status {
        RouteStatus::Static => (None, p.text_subtle, ""),
        RouteStatus::Confirmed => (
            Some(Lucide::CircleCheck),
            p.success,
            "mix phx.routes prints this route",
        ),
        RouteStatus::NotInDev => (
            Some(Lucide::CircleMinus),
            p.text_muted,
            "Not defined in dev (a Mix.env() condition); mix phx.routes agrees",
        ),
        RouteStatus::OnlyStatic => (
            Some(Lucide::TriangleAlert),
            p.warning,
            "Read from the source, but mix phx.routes did not print it",
        ),
        RouteStatus::OnlyMix => (
            Some(Lucide::TriangleAlert),
            p.warning,
            "Printed by mix phx.routes; not found in the router's source",
        ),
        RouteStatus::FromMacro => (
            Some(Lucide::Braces),
            p.text_muted,
            "Defined by a library macro; expanded by mix phx.routes",
        ),
        RouteStatus::Macro => (
            Some(Lucide::CircleDashed),
            p.text_muted,
            "A library macro's routes: Check with mix phx.routes to expand it",
        ),
    };
    let note = r.note.clone();
    div()
        .id(("phx-route-status", id))
        .w(STATUS_W)
        .flex_none()
        .flex()
        .justify_center()
        .when_some(icon_name, |d, n| {
            d.child(Icon::new(n).size(icon::SM).text_color(color))
                .tooltip(move |window, cx| {
                    let text: SharedString = match &note {
                        Some(n) => format!("{tip}. {n}").into(),
                        None => tip.into(),
                    };
                    gpui_kit::component::tooltip::Tooltip::new(text).build(window, cx)
                })
        })
        .into_any_element()
}

impl Render for PhoenixView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *design::colors(cx);
        let body: AnyElement = if !self.built {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(space::S2)
                .child(Spinner::new().small().color(p.text_muted))
                .child(
                    div()
                        .text_ui()
                        .text_color(p.text_muted)
                        .child("Reading the routers, schemas and migrations…"),
                )
                .into_any_element()
        } else if !self.adapters.any() {
            ui::empty_state(
                Lucide::Route,
                "Not a Phoenix or Ecto Project",
                "Iridis turns this view on when mix.lock (or mix.exs) lists phoenix, \
                 phoenix_live_view, ecto or ecto_sql.",
                cx,
            )
            .into_any_element()
        } else {
            match self.tab {
                Tab::Routes => self.render_routes(window, cx),
                Tab::Schemas => self.render_schemas(window, cx),
                Tab::Migrations => self.render_migrations(window, cx),
            }
        };
        div()
            .id("phoenix-view")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &ClosePhoenix, _, cx| cx.emit(PhoenixEvent::Close)))
            .on_action(cx.listener(|this, _: &PhoenixUp, _, cx| {
                let i = this.selected[this.tab.index()].saturating_sub(1);
                this.select(i, cx)
            }))
            .on_action(cx.listener(|this, _: &PhoenixDown, _, cx| {
                let i = this.selected[this.tab.index()] + 1;
                this.select(i, cx)
            }))
            .on_action(cx.listener(|this, _: &PhoenixOpen, _, cx| this.open_selected(cx)))
            .on_action(cx.listener(|this, _: &PhoenixFilter, window, cx| {
                this.filter.update(cx, |f, cx| f.focus(window, cx));
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.editor)
            .child(self.render_header(cx))
            .children(self.render_trust_banner(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::path_segments;

    #[test]
    fn path_segments_split_at_slashes() {
        // Count only: the colours need an app.
        let p = crate::design::Palette::light();
        assert_eq!(path_segments("/", &p).len(), 1);
        assert_eq!(path_segments("/products/:id/edit", &p).len(), 3);
        assert_eq!(path_segments("/files/*path", &p).len(), 2);
    }
}
