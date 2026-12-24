//! Editor groups (B-08; ADRs 0770-0777): split right and down, each group with its own
//! tabs, one file in several groups, focus and tab moves between groups, resizable
//! dividers, tab drag to a group or an edge, and the session's layout line.
//!
//! **One owner per file** (ADR 0771). A file's [`Tab`](super::Tab) keeps its editor
//! (`state`): the one with the undo history, the highlighter that edits the parse, the
//! language features and every decoration. Another group showing the same file shows a
//! [`Mirror`]: a read-only editor that takes each of the owner's edits right after it
//! (`mirror_edits`), with its own cursor, scroll and folds. The focused group's view of
//! its file is always the owner: focusing a group whose tab is a mirror swaps the two
//! views' cursor, scroll and folds and moves the owner there, so typing, undo, Vim, the
//! gutter and every action keep working on `tabs[active].state` as before splits.
//!
//! **Rendering** (ADR 0773). Each group is a [`GroupView`] entity drawn as a cached view:
//! a keystroke repaints the focused group (its editor is a view under it) and the frame
//! reuses the other groups' last paint. Editors' own notifications reach every group (they
//! observe it); those are tab, dirty and layout changes, not keystrokes.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::input::{
    Editor, EditorState, GutterDecoration, GutterDecorationCollection, InputEditsEvent,
    InputHitArea, LineDecorationCollection,
};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, InteractiveElementExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_doc::DocId;

use super::groups::{Axis, Dir, GroupId, Layout, LeafInfo, Node};
use super::{Editors, EditorsEvent, syntax};

/// The smallest a group gets when a divider is dragged.
const MIN_GROUP: Pixels = px(120.);
/// How far into a group a dragged tab must be to drop on an edge (a fraction of its size).
const EDGE: f32 = 0.25;
/// The drop preview's tint.
const DROP_ALPHA: f32 = 0.16;

/// The groups and their bookkeeping.
pub(super) struct Groups {
    /// The split tree.
    pub layout: Layout,
    /// The groups (any order; [`Layout::leaves`] is the reading order).
    pub list: Vec<Group>,
    /// The group with keyboard focus: its active tab is `Editors::active`.
    pub focused: GroupId,
    /// The group focused before (`<C-w>p`).
    pub previous: Option<GroupId>,
    next_id: GroupId,
    /// A left press in a group showing a mirror: focus moves there when it is released,
    /// so the press and a drag select in the mirror first (`settle_pending`).
    pending: Option<GroupId>,
    /// A restored layout waiting for its files (ADR 0775).
    plan: Option<Plan>,
}

impl Groups {
    /// One empty group.
    pub fn new() -> Groups {
        Groups {
            layout: Layout::single(1),
            list: vec![Group::new(1)],
            focused: 1,
            previous: None,
            next_id: 2,
            pending: None,
            plan: None,
        }
    }

    /// The number of groups.
    pub fn len(&self) -> usize {
        self.list.len()
    }

    fn ix(&self, id: GroupId) -> Option<usize> {
        self.list.iter().position(|g| g.id == id)
    }

    fn get(&self, id: GroupId) -> Option<&Group> {
        self.list.iter().find(|g| g.id == id)
    }

    fn get_mut(&mut self, id: GroupId) -> Option<&mut Group> {
        self.list.iter_mut().find(|g| g.id == id)
    }

    fn alloc(&mut self) -> GroupId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

/// One group: its tabs and the active one.
pub(super) struct Group {
    pub id: GroupId,
    pub tabs: Vec<GroupTab>,
    pub active: usize,
    view: Option<Entity<GroupView>>,
}

impl Group {
    fn new(id: GroupId) -> Group {
        Group {
            id,
            tabs: Vec::new(),
            active: 0,
            view: None,
        }
    }

    fn pinned(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    fn find(&self, doc: DocId) -> Option<usize> {
        self.tabs.iter().position(|t| t.doc == doc)
    }

    /// Removes tab `eix`, keeping `active` on the same tab or its neighbour.
    fn remove(&mut self, eix: usize) -> GroupTab {
        let t = self.tabs.remove(eix);
        if self.active > eix || (self.active == eix && self.active >= self.tabs.len()) {
            self.active = self.active.saturating_sub(1);
        }
        t
    }
}

/// A group's tab: a view of a document.
pub(super) struct GroupTab {
    pub doc: DocId,
    /// The view: the document's owner editor or one of its mirrors.
    pub state: Entity<EditorState>,
    /// Pinned tabs stay first and survive Close Other Tabs (ADR 0776).
    pub pinned: bool,
}

/// Another view of a document (ADR 0771).
pub(super) struct Mirror {
    pub state: Entity<EditorState>,
    /// The owner's gutter provider (icons, diagnostics, tests, breakpoints), shared.
    _gutter: Option<LineDecorationCollection>,
    /// The git change bars, copied from the owner's.
    strip: Option<GutterDecorationCollection>,
}

impl Mirror {
    /// Shows `bars` (the owner's git change bars) in this view's gutter too.
    pub fn set_git_bars(&mut self, bars: Vec<GutterDecoration>, cx: &mut App) {
        let state = &self.state;
        let strip = self.strip.get_or_insert_with(|| {
            state.update(cx, |s, cx| {
                s.create_gutter_decorations_collection(Vec::new(), cx)
            })
        });
        strip.set(bars, cx);
    }
}

/// A restored tab: its file, view string and whether it is pinned.
type PlanTab = (PathBuf, String, bool);

/// A restored layout (ADR 0775): the focused group, and each group's tabs and active tab.
struct Plan {
    focused: GroupId,
    groups: Vec<(GroupId, Vec<PlanTab>, usize)>,
}

/// A view's cursor, scroll and folds, moved between two views of one file.
pub(super) struct ViewState {
    sels: Vec<(Range<usize>, bool)>,
    x: Pixels,
    y: f64,
    folds: Vec<usize>,
}

impl ViewState {
    pub(super) fn of(s: &EditorState) -> ViewState {
        ViewState {
            sels: s.selections(),
            x: s.scroll_offset().x,
            y: s.scroll_y_f64(),
            folds: s
                .display_map()
                .folded_ranges()
                .iter()
                .map(|f| f.start_line)
                .collect(),
        }
    }

    pub(super) fn apply(self, s: &mut EditorState, cx: &mut Context<EditorState>) {
        s.unfold_all(cx);
        for line in self.folds {
            s.set_folded(line, true, cx);
        }
        s.set_selections(self.sels, cx);
        s.set_scroll_offset(point(self.x, px(self.y as f32)), cx);
        s.set_scroll_y_f64(self.y, cx);
    }
}

/// A group, drawn as a cached view (ADR 0773).
pub struct GroupView {
    editors: WeakEntity<Editors>,
    id: GroupId,
    _observe: Subscription,
}

impl GroupView {
    fn new(editors: &Entity<Editors>, id: GroupId, cx: &mut Context<Self>) -> GroupView {
        GroupView {
            editors: editors.downgrade(),
            id,
            _observe: cx.observe(editors, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for GroupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.id;
        match self.editors.upgrade() {
            Some(e) => e.update(cx, |e, cx| e.render_group(id, window, cx)),
            None => div().into_any_element(),
        }
    }
}

/// A tab being dragged: its group and its view.
#[derive(Clone)]
pub struct TabDrag {
    from: GroupId,
    view: EntityId,
    title: SharedString,
}

/// What a dragged tab looks like under the pointer.
struct TabDragView {
    title: SharedString,
}

impl Render for TabDragView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::design::{TypeScale as _, icon, radius, space};
        let p = *crate::design::colors(cx);
        div()
            .flex()
            .items_center()
            .gap(space::S1_5)
            .px(space::S3)
            .py(space::S1)
            .rounded(radius::SM)
            .bg(p.raised)
            .border_1()
            .border_color(p.border_strong)
            .shadow_md()
            .text_ui()
            .text_color(p.text)
            .child(Icon::new(IconName::File).size(icon::SM).text_color(p.link))
            .child(self.title.clone())
    }
}

/// A divider being dragged: the split (child indices from the root) and the boundary.
#[derive(Clone)]
pub struct SplitDrag {
    path: Rc<[usize]>,
    boundary: usize,
}

/// A divider drag draws nothing under the pointer.
struct SplitDragView;

impl Render for SplitDragView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Where a dragged tab drops in a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    /// Into the group.
    Center,
    /// Into a new group on that side.
    Edge(Dir),
}

/// The tab context menu's commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabCmd {
    Close,
    CloseOthers,
    CloseLeft,
    CloseRight,
    Pin,
    SplitRight,
    SplitDown,
    CopyPath,
}

impl Editors {
    // ---- Lookups -------------------------------------------------------------------

    /// The document index of `doc`.
    pub(super) fn doc_ix(&self, doc: DocId) -> Option<usize> {
        self.tabs.iter().position(|t| t.doc == doc)
    }

    /// The document shown in the focused group.
    pub(super) fn focused_doc_ix(&self) -> Option<usize> {
        let g = self.groups.get(self.groups.focused)?;
        let t = g.tabs.get(g.active)?;
        self.doc_ix(t.doc)
    }

    /// The group whose active tab shows `doc` (the focused one first).
    fn visible_group_of(&self, doc: DocId) -> Option<GroupId> {
        let shows = |g: &Group| g.tabs.get(g.active).is_some_and(|t| t.doc == doc);
        if self.groups.get(self.groups.focused).is_some_and(shows) {
            return Some(self.groups.focused);
        }
        self.groups.list.iter().find(|g| shows(g)).map(|g| g.id)
    }

    /// Where `state` is shown: (group index, tab index).
    fn find_view(&self, state: EntityId) -> Option<(usize, usize)> {
        self.groups.list.iter().enumerate().find_map(|(gi, g)| {
            g.tabs
                .iter()
                .position(|t| t.state.entity_id() == state)
                .map(|e| (gi, e))
        })
    }

    fn is_owner(&self, t: &GroupTab) -> bool {
        self.doc_ix(t.doc)
            .is_some_and(|ix| self.tabs[ix].state == t.state)
    }

    /// How many groups have a tab for `doc`.
    fn views_of(&self, doc: DocId) -> usize {
        self.groups
            .list
            .iter()
            .filter(|g| g.find(doc).is_some())
            .count()
    }

    /// The number of groups.
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    // ---- Placing and showing tabs ---------------------------------------------------

    /// A new document goes into the focused group after its active tab, unless a restored
    /// layout places it (`apply_restore_plan`).
    pub(super) fn place_new_tab(&mut self, ix: usize, activate: bool, _cx: &mut Context<Self>) {
        if !activate && self.groups.plan.is_some() {
            return;
        }
        let t = GroupTab {
            doc: self.tabs[ix].doc,
            state: self.tabs[ix].state.clone(),
            pinned: false,
        };
        let focused = self.groups.focused;
        let g = match self.groups.get_mut(focused) {
            Some(g) => g,
            None => {
                let id = self.groups.list[0].id;
                self.groups.focused = id;
                &mut self.groups.list[0]
            }
        };
        let at = if g.tabs.is_empty() {
            0
        } else {
            (g.active + 1).max(g.pinned())
        };
        g.tabs.insert(at, t);
        if at <= g.active && g.tabs.len() > 1 {
            g.active += 1;
        }
    }

    /// Shows document `ix`: in the group already showing it, else in the focused group (as
    /// another view when a hidden tab of another group has it). Go to definition, test
    /// failures and debugger stops come here through `open` and `jump_to`.
    pub(super) fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        let doc = tab.doc;
        let gid = self.visible_group_of(doc).unwrap_or(self.groups.focused);
        let eix = match self.groups.get(gid).and_then(|g| g.find(doc)) {
            Some(e) => e,
            None => self.add_view(gid, ix, None, window, cx),
        };
        self.show_entry(gid, eix, window, cx);
    }

    /// Adds a view of document `ix` to group `gid` at `at` (after its active tab by
    /// default): the owner when no group shows the file, else a new mirror.
    fn add_view(
        &mut self,
        gid: GroupId,
        ix: usize,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let doc = self.tabs[ix].doc;
        let owner = self.tabs[ix].state.entity_id();
        let state = if self.find_view(owner).is_some() {
            self.new_mirror(ix, window, cx)
        } else {
            self.tabs[ix].state.clone()
        };
        if self.groups.get(gid).is_none() {
            return 0;
        }
        let g = self.groups.get_mut(gid).expect("checked");
        let default = if g.tabs.is_empty() { 0 } else { g.active + 1 };
        let at = at.unwrap_or(default).clamp(g.pinned(), g.tabs.len());
        g.tabs.insert(
            at,
            GroupTab {
                doc,
                state,
                pinned: false,
            },
        );
        if at <= g.active && g.tabs.len() > 1 {
            g.active += 1;
        }
        at
    }

    /// Focuses group `gid` with tab `eix` active. A mirror there swaps places with the
    /// owner first (ADR 0771); then the document is made active and focused.
    pub(super) fn show_entry(
        &mut self,
        gid: GroupId,
        eix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gi) = self.groups.ix(gid) else {
            return;
        };
        if eix >= self.groups.list[gi].tabs.len() {
            return;
        }
        if self.groups.focused != gid {
            self.groups.previous = Some(self.groups.focused);
            self.groups.focused = gid;
        }
        self.groups.pending = None;
        self.groups.list[gi].active = eix;
        let doc = self.groups.list[gi].tabs[eix].doc;
        let Some(ix) = self.doc_ix(doc) else {
            return;
        };
        self.bring_owner(gi, eix, cx);
        self.drop_empty_groups();
        self.make_active(ix, window, cx);
        cx.emit(EditorsEvent::SessionChanged);
    }

    /// Shows the focused group's active tab (after a close or a move).
    pub(super) fn show_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gid = self.groups.focused;
        match self.groups.get(gid).map(|g| (g.active, g.tabs.is_empty())) {
            Some((eix, false)) => self.show_entry(gid, eix, window, cx),
            _ => {
                self.active = None;
                cx.emit(EditorsEvent::ActiveChanged);
                cx.notify();
            }
        }
    }

    /// The owner of tab (`gi`, `eix`)'s document moves into that tab, swapping cursor,
    /// scroll and folds with the mirror that was there.
    fn bring_owner(&mut self, gi: usize, eix: usize, cx: &mut Context<Self>) {
        let t = &self.groups.list[gi].tabs[eix];
        let Some(ix) = self.doc_ix(t.doc) else {
            return;
        };
        let owner = self.tabs[ix].state.clone();
        if t.state == owner {
            return;
        }
        let mirror = t.state.clone();
        let (vo, vm) = (
            ViewState::of(owner.read(cx)),
            ViewState::of(mirror.read(cx)),
        );
        owner.update(cx, |s, cx| vm.apply(s, cx));
        match self.find_view(owner.entity_id()) {
            Some((gj, ej)) => {
                mirror.update(cx, |s, cx| vo.apply(s, cx));
                self.groups.list[gj].tabs[ej].state = mirror;
            }
            // Not shown anywhere (should not happen): the mirror is no longer needed.
            None => self.tabs[ix].mirrors.retain(|m| m.state != mirror),
        }
        self.groups.list[gi].tabs[eix].state = owner;
    }

    /// Removes empty groups (one group always stays). Not while a restored layout waits
    /// for its files: its groups are empty until then.
    fn drop_empty_groups(&mut self) {
        if self.groups.plan.is_some() {
            return;
        }
        while self.groups.len() > 1 {
            let Some(gi) = self.groups.list.iter().position(|g| g.tabs.is_empty()) else {
                break;
            };
            let id = self.groups.list[gi].id;
            self.groups.layout.remove(id);
            self.groups.list.remove(gi);
            if self.groups.previous == Some(id) {
                self.groups.previous = None;
            }
            if self.groups.focused == id {
                self.groups.focused = self
                    .groups
                    .previous
                    .filter(|p| self.groups.get(*p).is_some())
                    .unwrap_or_else(|| self.groups.layout.leaves()[0]);
            }
        }
    }

    /// Removes every tab of `doc` (its document is closing); mirrors go with the document.
    pub(super) fn drop_entries_of(&mut self, doc: DocId) {
        for g in &mut self.groups.list {
            while let Some(e) = g.find(doc) {
                g.remove(e);
            }
        }
        self.drop_empty_groups();
    }

    /// Discards one view (`gid`, `eix`) of a document that has others. When it is the
    /// owner, another view (the one shown first) takes the owner's place.
    fn discard_view(&mut self, gid: GroupId, eix: usize, cx: &mut Context<Self>) {
        let Some(gi) = self.groups.ix(gid) else {
            return;
        };
        let t = self.groups.list[gi].remove(eix);
        let Some(ix) = self.doc_ix(t.doc) else {
            return;
        };
        if self.tabs[ix].state == t.state {
            // Promote another view: prefer one that is shown.
            let doc = t.doc;
            let other = self
                .groups
                .list
                .iter()
                .enumerate()
                .filter_map(|(gj, g)| g.find(doc).map(|e| (gj, e, g.active == e)))
                .max_by_key(|(_, _, shown)| *shown);
            if let Some((gj, ej, _)) = other {
                let m = self.groups.list[gj].tabs[ej].state.clone();
                let v = ViewState::of(m.read(cx));
                t.state.update(cx, |s, cx| v.apply(s, cx));
                self.groups.list[gj].tabs[ej].state = t.state.clone();
                self.tabs[ix].mirrors.retain(|x| x.state != m);
            }
        } else {
            self.tabs[ix].mirrors.retain(|x| x.state != t.state);
        }
    }

    // ---- Mirrors (ADR 0771) -----------------------------------------------------------

    /// A new read-only view of document `ix`, at the owner's cursor and scroll.
    fn new_mirror(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        let tab = &self.tabs[ix];
        let owner = tab.state.clone();
        let (text, view) = {
            let s = owner.read(cx);
            (SharedString::from(s.text().to_string()), ViewState::of(s))
        };
        let (lang, parse) = (tab.lang, tab.parse.clone());
        let state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang.id)
                .folding(parse.is_some())
                .soft_wrap(false)
                .default_value(text)
        });
        if let Some(p) = &parse {
            let factory = syntax::follower_factory(p.clone());
            state.update(cx, |s, cx| s.set_highlighter_factory(factory, cx));
        }
        self.toggles.apply(&state, window, cx);
        let folds = owner.read(cx).fold_candidates().to_vec();
        state.update(cx, |s, cx| {
            s.set_readonly(true, cx);
            if !folds.is_empty() {
                s.apply_highlighter_fold_candidates(folds, cx);
            }
            view.apply(s, cx);
        });
        let gutter = tab.gutter.as_ref().map(|(_, g)| {
            let g = g.clone();
            state.update(cx, |s, cx| s.create_line_decorations_collection(g, cx))
        });
        self.tabs[ix].mirrors.push(Mirror {
            state: state.clone(),
            _gutter: gutter,
            strip: None,
        });
        self.git_mirror_bars(ix, cx);
        state
    }

    /// The owner's edits, applied to each mirror of document `ix` in the order the owner
    /// made them; a mirror whose length then differs is resynced (ADR 0001's check).
    pub(super) fn mirror_edits(
        &mut self,
        ix: usize,
        ev: &InputEditsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(want) = ev.edits().last().map(|(_, after)| after.len()) else {
            return;
        };
        let edits: Vec<(usize, usize, String)> = ev
            .edits()
            .iter()
            .map(|(e, after)| {
                let mut t = String::with_capacity(e.new_end_byte - e.start_byte);
                for c in after.slice(e.start_byte..e.new_end_byte).chunks() {
                    t.push_str(c);
                }
                (e.start_byte, e.old_end_byte, t)
            })
            .collect();
        let mut stale = false;
        for m in &self.tabs[ix].mirrors {
            m.state.update(cx, |s, cx| {
                for (start, old_end, text) in &edits {
                    follow_edit(s, *start, *old_end, text, window, cx);
                }
                stale |= s.text().len() != want;
            });
        }
        if stale {
            log::error!(
                "{}: a view lost step with the editor; resyncing it",
                self.tabs[ix].title
            );
            crate::perf_edit::view_resynced();
            self.resync_mirrors(ix, window, cx);
        }
    }

    /// Typing paused: every mirror's text must be the owner's (a rope compare per view).
    pub(super) fn check_mirrors(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let owner = self.tabs[ix].state.read(cx).text().clone();
        let stale = self.tabs[ix]
            .mirrors
            .iter()
            .any(|m| *m.state.read(cx).text() != owner);
        if stale {
            log::error!(
                "{}: a view differs from the editor; resyncing it",
                self.tabs[ix].title
            );
            crate::perf_edit::view_resynced();
            self.resync_mirrors(ix, window, cx);
        }
    }

    /// Gives every mirror of document `ix` the owner's whole text, keeping its cursor and
    /// scroll (a reload, or a mirror out of step).
    pub(super) fn resync_mirrors(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs[ix].mirrors.is_empty() {
            return;
        }
        let text = SharedString::from(self.tabs[ix].state.read(cx).text().to_string());
        for m in &self.tabs[ix].mirrors {
            m.state.update(cx, |s, cx| {
                if *s.text() == text.as_ref() {
                    return;
                }
                let v = ViewState::of(s);
                s.set_value(text.clone(), window, cx);
                v.apply(s, cx);
            });
        }
    }

    // ---- Splitting and moving ---------------------------------------------------------

    /// Split Right / Split Down (and `:vsp`, `:sp`): a new group beside the focused one,
    /// showing its file, takes the focus. With `path`, the new group opens that file.
    pub fn split(
        &mut self,
        dir: Dir,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = path
            .as_ref()
            .map(|p| self.tabs.iter().position(|t| t.path == *p));
        let ix = match open {
            Some(Some(ix)) => Some(ix),
            Some(None) => None,
            None => match self.active {
                Some(ix) => Some(ix),
                None => {
                    cx.emit(EditorsEvent::Notice(
                        "Open a file to split the editor".into(),
                    ));
                    return;
                }
            },
        };
        let new = self.groups.alloc();
        if !self.groups.layout.split(self.groups.focused, dir, new) {
            return;
        }
        self.groups.list.push(Group::new(new));
        match ix {
            Some(ix) => {
                let eix = self.add_view(new, ix, Some(0), window, cx);
                self.show_entry(new, eix, window, cx);
            }
            None => {
                // A file not open yet opens in the new, focused group.
                self.groups.previous = Some(self.groups.focused);
                self.groups.focused = new;
                if let Some(p) = path {
                    self.open(p, None, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Focus the group in `dir` (Ctrl+K arrows, `<C-w>hjkl`). Returns whether there is one.
    pub fn focus_group_dir(
        &mut self,
        dir: Dir,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.groups.layout.neighbor(self.groups.focused, dir) {
            Some(g) => {
                self.focus_group(g, window, cx);
                true
            }
            None => false,
        }
    }

    /// Focus the `n`th group (0-based, reading order; Ctrl+1/2/3).
    pub fn focus_group_nth(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.groups.layout.leaves().get(n) {
            Some(&g) => self.focus_group(g, window, cx),
            None => cx.emit(EditorsEvent::Notice(
                format!("There is no group {}", n + 1).into(),
            )),
        }
    }

    /// Focus the next (`delta` 1) or previous group in reading order, wrapping
    /// (`<C-w>w`, `<C-w>W`).
    pub fn focus_group_cycle(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let leaves = self.groups.layout.leaves();
        let n = leaves.len() as isize;
        if n < 2 {
            return;
        }
        let at = leaves
            .iter()
            .position(|g| *g == self.groups.focused)
            .unwrap_or(0) as isize;
        let g = leaves[(at + delta).rem_euclid(n) as usize];
        self.focus_group(g, window, cx);
    }

    /// Focus the group focused before (`<C-w>p`), or the first or last (`<C-w>t`, `b`).
    pub fn focus_group_special(
        &mut self,
        which: char,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leaves = self.groups.layout.leaves();
        let g = match which {
            'p' => self.groups.previous,
            't' => leaves.first().copied(),
            _ => leaves.last().copied(),
        };
        if let Some(g) = g.filter(|g| self.groups.get(*g).is_some()) {
            self.focus_group(g, window, cx);
        }
    }

    fn focus_group(&mut self, gid: GroupId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.groups.get(gid) else {
            return;
        };
        if g.tabs.is_empty() {
            self.groups.previous = Some(self.groups.focused);
            self.groups.focused = gid;
            self.active = None;
            cx.emit(EditorsEvent::ActiveChanged);
            cx.notify();
            return;
        }
        let eix = g.active;
        self.show_entry(gid, eix, window, cx);
    }

    /// Move the focused group's tab to the group in `dir` (Ctrl+Alt+arrows), or into a
    /// new group on that side when there is none.
    pub fn move_tab_dir(&mut self, dir: Dir, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.groups.focused;
        let Some(g) = self.groups.get(from) else {
            return;
        };
        if g.tabs.is_empty() {
            return;
        }
        let (eix, alone) = (g.active, g.tabs.len() == 1);
        let to = match self.groups.layout.neighbor(from, dir) {
            Some(to) => to,
            None if alone => {
                cx.emit(EditorsEvent::Notice("No group there".into()));
                return;
            }
            None => {
                let new = self.groups.alloc();
                self.groups.layout.split(from, dir, new);
                self.groups.list.push(Group::new(new));
                new
            }
        };
        self.move_entry(from, eix, to, None, window, cx);
    }

    /// Moves tab (`from`, `eix`) to group `to` at `at` (after its active tab by default).
    /// Within one group it is a reorder. A group left empty closes.
    fn move_entry(
        &mut self,
        from: GroupId,
        eix: usize,
        to: GroupId,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(fi), Some(ti)) = (self.groups.ix(from), self.groups.ix(to)) else {
            return;
        };
        if eix >= self.groups.list[fi].tabs.len() {
            return;
        }
        if fi == ti {
            let g = &mut self.groups.list[fi];
            let t = g.tabs.remove(eix);
            let pinned = g.pinned();
            let at = at
                .map(|a| if a > eix { a - 1 } else { a })
                .unwrap_or(g.tabs.len());
            let at = if t.pinned {
                at.min(pinned)
            } else {
                at.clamp(pinned, g.tabs.len())
            };
            g.tabs.insert(at, t);
            self.show_entry(to, at, window, cx);
            return;
        }
        let t = self.groups.list[fi].remove(eix);
        let target = &mut self.groups.list[ti];
        let at = match target.find(t.doc) {
            // The group has the file already: the moved view replaces that tab.
            Some(e) => {
                let old = std::mem::replace(&mut target.tabs[e].state, t.state.clone());
                if let Some(ix) = self.doc_ix(t.doc) {
                    if self.tabs[ix].state == old {
                        // The replaced tab was the owner: it keeps the moved view's place.
                        let v = ViewState::of(t.state.read(cx));
                        old.update(cx, |s, cx| v.apply(s, cx));
                        self.groups.list[ti].tabs[e].state = old;
                        self.tabs[ix].mirrors.retain(|m| m.state != t.state);
                    } else {
                        self.tabs[ix].mirrors.retain(|m| m.state != old);
                    }
                }
                e
            }
            None => {
                let pinned = target.pinned();
                let default = if target.tabs.is_empty() {
                    0
                } else {
                    target.active + 1
                };
                let at = at.unwrap_or(default).clamp(pinned, target.tabs.len());
                target.tabs.insert(at, GroupTab { pinned: false, ..t });
                at
            }
        };
        self.show_entry(to, at, window, cx);
        cx.notify();
    }

    // ---- Closing ----------------------------------------------------------------------

    /// Close the focused group's tab (Ctrl+W).
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_focused_view(false, window, cx);
    }

    /// Close the focused group's tab (`:q`, `:q!` with `force`).
    pub(super) fn close_focused_view(
        &mut self,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gid = self.groups.focused;
        if let Some(eix) = self
            .groups
            .get(gid)
            .filter(|g| !g.tabs.is_empty())
            .map(|g| g.active)
        {
            self.close_entry(gid, eix, force, window, cx);
        }
    }

    /// Closes tab (`gid`, `eix`): only this view when the file has others; the file (asking
    /// first when it has unsaved changes, unless `force`) when this is its last view.
    pub(super) fn close_entry(
        &mut self,
        gid: GroupId,
        eix: usize,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.groups.get(gid).and_then(|g| g.tabs.get(eix)) else {
            return;
        };
        let doc = t.doc;
        let Some(ix) = self.doc_ix(doc) else {
            return;
        };
        if self.views_of(doc) > 1 {
            let was_focused = gid == self.groups.focused;
            self.discard_view(gid, eix, cx);
            self.drop_empty_groups();
            if was_focused || self.active.is_none() {
                self.show_focused(window, cx);
            } else {
                self.active = self.focused_doc_ix();
            }
            cx.emit(EditorsEvent::SessionChanged);
            cx.notify();
        } else if force {
            self.remove_tab(ix, window, cx);
        } else {
            self.close(ix, window, cx);
        }
    }

    /// Closes several tabs of the focused group: views of files shown elsewhere go, clean
    /// files close, and files with unsaved changes are asked about once, together.
    fn close_entries(
        &mut self,
        keep: impl Fn(usize, &GroupTab) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gid = self.groups.focused;
        let Some(g) = self.groups.get(gid) else {
            return;
        };
        let victims: Vec<EntityId> = g
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, t)| !keep(*i, t))
            .map(|(_, t)| t.state.entity_id())
            .collect();
        self.close_views(victims, window, cx);
    }

    /// Closes the views `victims` (see `close_entries`).
    fn close_views(&mut self, victims: Vec<EntityId>, window: &mut Window, cx: &mut Context<Self>) {
        let mut dirty: Vec<DocId> = Vec::new();
        for v in victims {
            let Some((gi, eix)) = self.find_view(v) else {
                continue;
            };
            let (gid, doc) = (self.groups.list[gi].id, self.groups.list[gi].tabs[eix].doc);
            if self.views_of(doc) > 1 {
                self.discard_view(gid, eix, cx);
                continue;
            }
            let Some(ix) = self.doc_ix(doc) else { continue };
            if let Some(d) = self.store.get_mut(self.tabs[ix].doc) {
                self.tabs[ix].dirty = d.refresh_dirty();
            }
            if self.tabs[ix].dirty {
                dirty.push(doc);
            } else {
                self.remove_tab(ix, window, cx);
            }
        }
        self.drop_empty_groups();
        self.show_focused(window, cx);
        match dirty.len() {
            0 => {}
            1 => {
                if let Some(ix) = self.doc_ix(dirty[0]) {
                    self.close(ix, window, cx);
                }
            }
            n => self.ask_close_dirty(dirty, n, window, cx),
        }
        cx.emit(EditorsEvent::SessionChanged);
        cx.notify();
    }

    /// One question for several files with unsaved changes: Save All, Don't Save, Cancel.
    fn ask_close_dirty(
        &mut self,
        docs: Vec<DocId>,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Save changes to {n} files?"),
            Some("Your changes will be lost if you don't save them."),
            &["Save All", "Don't Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = answer.await else { return };
            this.update_in(cx, |this, window, cx| {
                for doc in docs {
                    let Some(ix) = this.doc_ix(doc) else { continue };
                    match choice {
                        0 => this.save(ix, false, Some(()), window, cx),
                        1 => this.remove_tab(ix, window, cx),
                        _ => {}
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Close Other Tabs (pinned tabs stay).
    pub fn close_other_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.groups.get(self.groups.focused).map(|g| g.active) else {
            return;
        };
        self.close_entries(move |i, t| i == active || t.pinned, window, cx);
    }

    /// Close Tabs to the Left (`left`) or to the Right of the active one (pinned tabs stay).
    pub fn close_tabs_beside(&mut self, left: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.groups.get(self.groups.focused).map(|g| g.active) else {
            return;
        };
        self.close_entries(
            move |i, t| t.pinned || if left { i >= active } else { i <= active },
            window,
            cx,
        );
    }

    /// Close the focused group (`<C-w>c`, `<C-w>q`): its tabs close as by Close Tab.
    pub fn close_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_entries(|_, _| false, window, cx);
    }

    /// Close every other group (`<C-w>o`).
    pub fn close_other_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.groups.focused;
        let victims: Vec<EntityId> = self
            .groups
            .list
            .iter()
            .filter(|g| g.id != focused)
            .flat_map(|g| g.tabs.iter().map(|t| t.state.entity_id()))
            .collect();
        self.close_views(victims, window, cx);
    }

    /// Make every group the same size (`<C-w>=`).
    pub fn equalize_groups(&mut self, cx: &mut Context<Self>) {
        self.groups.layout.equalize();
        cx.emit(EditorsEvent::SessionChanged);
        cx.notify();
    }

    // ---- Tabs in the focused group ----------------------------------------------------

    /// Next (`delta` 1) or previous tab of the focused group, wrapping.
    pub fn cycle(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let gid = self.groups.focused;
        let Some(g) = self.groups.get(gid) else {
            return;
        };
        let n = g.tabs.len() as isize;
        if n > 1 {
            let eix = (g.active as isize + delta).rem_euclid(n) as usize;
            self.show_entry(gid, eix, window, cx);
        }
    }

    /// First Tab (`last` false) or Last Tab of the focused group.
    pub fn first_last_tab(&mut self, last: bool, window: &mut Window, cx: &mut Context<Self>) {
        let gid = self.groups.focused;
        let Some(n) = self
            .groups
            .get(gid)
            .map(|g| g.tabs.len())
            .filter(|n| *n > 0)
        else {
            return;
        };
        self.show_entry(gid, if last { n - 1 } else { 0 }, window, cx);
    }

    /// Pin Tab: pins the focused group's tab (it moves to the end of the pinned ones), or
    /// unpins a pinned one (it moves just after them).
    pub fn toggle_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gid = self.groups.focused;
        let Some(g) = self.groups.get_mut(gid) else {
            return;
        };
        let Some(mut t) = (g.active < g.tabs.len()).then(|| g.tabs.remove(g.active)) else {
            return;
        };
        t.pinned = !t.pinned;
        let pinned = t.pinned;
        let at = g.pinned();
        g.tabs.insert(at, t);
        let title = self
            .groups
            .get(gid)
            .and_then(|g| g.tabs.get(at))
            .and_then(|t| self.doc_ix(t.doc).map(|ix| self.tabs[ix].title.clone()));
        self.show_entry(gid, at, window, cx);
        if let Some(title) = title {
            cx.emit(EditorsEvent::Notice(
                format!("{} {title}", if pinned { "Pinned" } else { "Unpinned" }).into(),
            ));
        }
        cx.notify();
    }

    /// Keeps the focused group's tabs in `order` (a restore without a saved layout).
    pub(super) fn reorder_focused_group(&mut self, order: &[PathBuf]) {
        let focused = self.groups.focused;
        let rank: Vec<(DocId, usize)> = self
            .tabs
            .iter()
            .map(|t| {
                let r = order
                    .iter()
                    .position(|o| *o == t.path)
                    .unwrap_or(usize::MAX);
                (t.doc, r)
            })
            .collect();
        let Some(g) = self.groups.get_mut(focused) else {
            return;
        };
        let active = g.tabs.get(g.active).map(|t| t.state.entity_id());
        g.tabs.sort_by_key(|t| {
            (
                !t.pinned,
                rank.iter()
                    .find(|(d, _)| *d == t.doc)
                    .map_or(usize::MAX, |r| r.1),
            )
        });
        if let Some(a) = active
            && let Some(e) = g.tabs.iter().position(|t| t.state.entity_id() == a)
        {
            g.active = e;
        }
    }

    // ---- The mouse ----------------------------------------------------------------------

    /// A press in a group without focus. Its owner editor takes the press as it is, after
    /// the group takes focus; a mirror takes a left press itself (a click or a drag
    /// selection) and the focus moves at the release; other buttons focus the group with
    /// the caret at the press.
    fn press_unfocused(
        &mut self,
        gid: GroupId,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(g) = self.groups.get(gid) else {
            return;
        };
        let Some(t) = g.tabs.get(g.active) else {
            self.focus_group(gid, window, cx);
            return;
        };
        let eix = g.active;
        if self.is_owner(t) {
            self.show_entry(gid, eix, window, cx);
            return;
        }
        if ev.button == MouseButton::Left {
            self.groups.pending = Some(gid);
            return;
        }
        let at = t
            .state
            .read(cx)
            .hit_test(ev.position)
            .and_then(|h| match h.area {
                InputHitArea::Text { offset, .. } => Some(offset),
                _ => None,
            });
        self.show_entry(gid, eix, window, cx);
        if let (Some(at), Some(ix)) = (at, self.active) {
            self.tabs[ix]
                .state
                .update(cx, |s, cx| s.set_selected_range(at..at, cx));
        }
        cx.stop_propagation();
    }

    /// The mouse button was released: a pending focus move happens now (after the mirror
    /// finished handling the release).
    fn settle_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(gid) = self.groups.pending.take() {
            cx.defer_in(window, move |this, window, cx| {
                this.focus_group(gid, window, cx)
            });
        }
    }

    fn drop_tab(
        &mut self,
        d: &TabDrag,
        target: GroupId,
        zone: Zone,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((fi, eix)) = self.find_view(d.view) else {
            return;
        };
        let from = self.groups.list[fi].id;
        match zone {
            Zone::Center => self.move_entry(from, eix, target, at, window, cx),
            Zone::Edge(dir) => {
                if from == target && self.groups.list[fi].tabs.len() == 1 {
                    return;
                }
                let new = self.groups.alloc();
                if !self.groups.layout.split(target, dir, new) {
                    return;
                }
                self.groups.list.push(Group::new(new));
                self.move_entry(from, eix, new, None, window, cx);
            }
        }
    }

    fn tab_command(
        &mut self,
        cmd: TabCmd,
        gid: GroupId,
        eix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cmd == TabCmd::Close {
            self.close_entry(gid, eix, false, window, cx);
            return;
        }
        self.show_entry(gid, eix, window, cx);
        match cmd {
            TabCmd::Close => {}
            TabCmd::CloseOthers => self.close_other_tabs(window, cx),
            TabCmd::CloseLeft => self.close_tabs_beside(true, window, cx),
            TabCmd::CloseRight => self.close_tabs_beside(false, window, cx),
            TabCmd::Pin => self.toggle_pin(window, cx),
            TabCmd::SplitRight => self.split(Dir::Right, None, window, cx),
            TabCmd::SplitDown => self.split(Dir::Down, None, window, cx),
            TabCmd::CopyPath => {
                if let Some(t) = self.active() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        t.path.to_string_lossy().into_owned(),
                    ));
                }
            }
        }
    }

    // ---- Session (ADR 0775) -------------------------------------------------------------

    /// The views in session order (group after group, in reading order) and the focused
    /// group's active one's index.
    pub(super) fn session_views(&self) -> (Vec<(DocId, Entity<EditorState>)>, Option<usize>) {
        let mut out = Vec::new();
        let mut active = None;
        for id in self.groups.layout.leaves() {
            let Some(g) = self.groups.get(id) else {
                continue;
            };
            for (e, t) in g.tabs.iter().enumerate() {
                if id == self.groups.focused && e == g.active {
                    active = Some(out.len());
                }
                out.push((t.doc, t.state.clone()));
            }
        }
        (out, active)
    }

    /// The session's `editor-groups` layout line, when there is more than one group or a
    /// pinned tab (else nothing: a session without it is one group).
    pub fn groups_layout_line(&self) -> Option<String> {
        let pinned = self.groups.list.iter().any(|g| g.pinned() > 0);
        if self.groups.len() < 2 && !pinned {
            return None;
        }
        let line = self.groups.layout.encode(self.groups.focused, |id| {
            self.groups
                .get(id)
                .map_or_else(LeafInfo::default, |g| LeafInfo {
                    tabs: g.tabs.len(),
                    active: g.active,
                    pinned: g.pinned(),
                })
        });
        Some(format!("editor-groups {line}"))
    }

    /// Before a restore: the saved layout (`editor-groups` line of `layout`) for the saved
    /// documents `entries` (path and view, in session order). The groups exist from now,
    /// so the first frame has the split; the files fill them as they load.
    pub fn set_restore_groups(&mut self, layout: &str, entries: Vec<(PathBuf, String)>) {
        let Some(line) = layout
            .lines()
            .find_map(|l| l.strip_prefix("editor-groups "))
        else {
            return;
        };
        let first = self.groups.next_id;
        let Some((tree, focused, infos)) = Layout::decode(line, first) else {
            log::warn!("session: unreadable editor layout; one group");
            return;
        };
        if infos.iter().map(|i| i.tabs).sum::<usize>() != entries.len() {
            log::warn!("session: the editor layout does not match the files; one group");
            return;
        }
        let ids = tree.leaves();
        self.groups.next_id = first + ids.len() as GroupId;
        let mut it = entries.into_iter();
        let groups = ids
            .iter()
            .zip(&infos)
            .map(|(id, info)| {
                let tabs: Vec<(PathBuf, String, bool)> = (0..info.tabs)
                    .filter_map(|i| it.next().map(|(p, v)| (p, v, i < info.pinned)))
                    .collect();
                (*id, tabs, info.active)
            })
            .collect();
        self.groups.layout = tree;
        self.groups.list = ids.iter().map(|id| Group::new(*id)).collect();
        self.groups.focused = focused;
        self.groups.previous = None;
        self.groups.plan = Some(Plan { focused, groups });
    }

    /// The restore's files are open: each group gets its tabs, views and pins as saved.
    /// Files that could not be read are left out; a group left empty closes.
    pub(super) fn apply_restore_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.groups.plan.take() else {
            if self.active.is_none() && self.focused_doc_ix().is_some() {
                self.show_focused(window, cx);
            }
            return;
        };
        for (id, tabs, active) in plan.groups {
            let mut order: Vec<EntityId> = Vec::with_capacity(tabs.len());
            let mut shown = None;
            for (i, (path, view, pinned)) in tabs.into_iter().enumerate() {
                let Some(ix) = self.tabs.iter().position(|t| t.path == path) else {
                    continue;
                };
                let doc = self.tabs[ix].doc;
                let Some(g) = self.groups.get(id) else { break };
                let eix = match g.find(doc) {
                    // One view of a file per group: a repeat is dropped.
                    Some(e) if order.contains(&g.tabs[e].state.entity_id()) => continue,
                    Some(e) => e,
                    None => {
                        let n = g.tabs.len();
                        self.add_view(id, ix, Some(n), window, cx)
                    }
                };
                let Some(t) = self.groups.get_mut(id).and_then(|g| g.tabs.get_mut(eix)) else {
                    continue;
                };
                t.pinned = pinned;
                let state = t.state.clone();
                super::session_view::apply_view(&state, &view, cx);
                if i == active {
                    shown = Some(state.entity_id());
                }
                order.push(state.entity_id());
            }
            if let Some(g) = self.groups.get_mut(id) {
                // As saved; anything else (a file named on the command line) after.
                g.tabs.sort_by_key(|t| {
                    order
                        .iter()
                        .position(|o| *o == t.state.entity_id())
                        .unwrap_or(usize::MAX)
                });
                g.active = shown
                    .and_then(|a| g.tabs.iter().position(|t| t.state.entity_id() == a))
                    .unwrap_or(0);
            }
        }
        // Files the plan did not name (a command-line file) stay where they were put.
        self.drop_empty_groups();
        if self.groups.get(plan.focused).is_some() {
            self.groups.focused = plan.focused;
        }
        self.show_focused(window, cx);
        cx.notify();
    }

    // ---- Rendering (ADR 0773) -----------------------------------------------------------

    /// The groups in their split tree.
    pub(super) fn render_groups(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let me = cx.entity();
        for g in &mut self.groups.list {
            if g.view.is_none() {
                let id = g.id;
                g.view = Some(cx.new(|cx| GroupView::new(&me, id, cx)));
            }
        }
        let root = self.groups.layout.root().clone();
        let mut path = Vec::new();
        let body = self.render_node(&root, &mut path, cx);
        div()
            .id("editor-groups")
            .size_full()
            .flex()
            .bg(cx.theme().background)
            .capture_any_mouse_up(
                cx.listener(|this, _: &MouseUpEvent, window, cx| this.settle_pending(window, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, cx| this.settle_pending(window, cx)),
            )
            .child(body)
            .into_any_element()
    }

    fn render_node(
        &mut self,
        n: &Node,
        path: &mut Vec<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match n {
            Node::Leaf(id) => match self.groups.get(*id).and_then(|g| g.view.clone()) {
                Some(v) => AnyView::from(v)
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element(),
                None => div().size_full().into_any_element(),
            },
            Node::Split { axis, children } => {
                let row = *axis == Axis::Row;
                let here: Rc<[usize]> = Rc::from(path.as_slice());
                let id = SharedString::from(format!("split{here:?}"));
                let mut el = div().id(id).size_full().flex().when(!row, |d| d.flex_col());
                let count = children.len();
                for (i, (f, c)) in children.iter().enumerate() {
                    path.push(i);
                    let child = self.render_node(c, path, cx);
                    path.pop();
                    let mut cell = div()
                        .relative()
                        .flex_none()
                        .flex_basis(relative(*f))
                        .min_w_0()
                        .min_h_0()
                        .when(row, |d| d.h_full())
                        .when(!row, |d| d.w_full())
                        .child(child);
                    if i > 0 {
                        let drag = SplitDrag {
                            path: here.clone(),
                            boundary: i - 1,
                        };
                        let gaxis = if row {
                            gpui_kit::Axis::Horizontal
                        } else {
                            gpui_kit::Axis::Vertical
                        };
                        let p2 = here.clone();
                        cell =
                            cell.child(
                                gpui_kit::component::resizable::resize_handle::<
                                    SplitDrag,
                                    SplitDragView,
                                >(("split-handle", i), gaxis)
                                .on_drag(drag, |_, _, _, cx| cx.new(|_| SplitDragView))
                                .on_double_click(
                                    cx.listener(move |this, _, _, cx| this.equalize_split(&p2, cx)),
                                ),
                            );
                    }
                    el = el.child(cell);
                }
                let _ = count;
                let here2 = here.clone();
                el.on_drag_move::<SplitDrag>(cx.listener(
                    move |this, ev: &DragMoveEvent<SplitDrag>, _, cx| {
                        let d = ev.drag(cx);
                        if *d.path != *here2 {
                            return;
                        }
                        let b = ev.bounds;
                        let (pos, start, size) = if row {
                            (ev.event.position.x, b.left(), b.size.width)
                        } else {
                            (ev.event.position.y, b.top(), b.size.height)
                        };
                        if size <= Pixels::ZERO {
                            return;
                        }
                        let at = (pos - start) / size;
                        let min = (MIN_GROUP / size).min(0.45);
                        let (path, boundary) = (d.path.clone(), d.boundary);
                        if this.groups.layout.resize(&path, boundary, at, min) {
                            cx.emit(EditorsEvent::SessionChanged);
                            cx.notify();
                        }
                    },
                ))
                .into_any_element()
            }
        }
    }

    /// A double click on a divider: the split's groups get equal shares.
    fn equalize_split(&mut self, path: &[usize], cx: &mut Context<Self>) {
        let mut l = self.groups.layout.clone();
        // Equal shares at this split only: move each boundary to i/n.
        let n = {
            let mut node = l.root();
            for &i in path {
                match node {
                    Node::Split { children, .. } => node = &children[i].1,
                    Node::Leaf(_) => return,
                }
            }
            match node {
                Node::Split { children, .. } => children.len(),
                Node::Leaf(_) => return,
            }
        };
        for b in 0..n - 1 {
            l.resize(path, b, (b + 1) as f32 / n as f32, 0.0);
        }
        self.groups.layout = l;
        cx.emit(EditorsEvent::SessionChanged);
        cx.notify();
    }

    /// One group: its tab strip, crumbs, banner and editor (the focused group also gets
    /// the gutter's handlers, the overlays and Vim's command line).
    pub(super) fn render_group(
        &mut self,
        gid: GroupId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::design::{self, size};
        let Some(gi) = self.groups.ix(gid) else {
            return div().into_any_element();
        };
        let focused = gid == self.groups.focused;
        let p = *design::colors(cx);
        let (bg, tab_bar, border) = {
            let t = cx.theme();
            (t.background, t.tab_bar, t.border)
        };
        let n = self.groups.list[gi].tabs.len();
        let tabs: Vec<AnyElement> = (0..n)
            .map(|e| self.render_tab(gid, e, focused, cx).into_any_element())
            .collect();
        let strip = div()
            .id("tab-strip")
            .h(size::TAB_STRIP)
            .flex_none()
            .flex()
            .bg(tab_bar)
            .border_b_1()
            .border_color(border)
            .overflow_x_scroll()
            .children(tabs)
            .child(
                // The strip's empty end: a dropped tab goes last.
                div()
                    .id("tab-strip-end")
                    .flex_1()
                    .min_w(size::ICON_BUTTON)
                    .h_full()
                    .drag_over::<TabDrag>(move |s, _, _, _| s.bg(p.hover))
                    .on_drop(cx.listener(move |this, d: &TabDrag, window, cx| {
                        let n = this.groups.get(gid).map_or(0, |g| g.tabs.len());
                        this.drop_tab(d, gid, Zone::Center, Some(n), window, cx)
                    })),
            );
        let dragging = cx.has_active_drag();
        let g = &self.groups.list[gi];
        let Some(t) = g.tabs.get(g.active) else {
            // An empty group (a split whose file is loading, or a restore in progress).
            return div()
                .size_full()
                .flex()
                .flex_col()
                .bg(bg)
                .child(strip)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .when(dragging, |d| d.children(self.drop_zones(gid, cx))),
                )
                .into_any_element();
        };
        let Some(ix) = self.doc_ix(t.doc) else {
            return div().into_any_element();
        };
        let state = t.state.clone();
        let tab = &self.tabs[ix];
        let editor = Editor::new(&state).bordered(false).h_full();
        let body = if focused {
            let active_path = tab.path.clone();
            let conflict = tab.conflict.is_some().then(|| tab.title.clone());
            let mut editor = editor;
            // Elixir: Rename… and Refactor ▸ first (C-19; ADR 0547), the debugger's (DBG-10),
            // then the editor's own.
            if tab.lang.is_elixir() {
                let state = state.downgrade();
                editor = editor.context_menu(move |menu, _, cx| {
                    let menu = crate::live_ui::context_menu(crate::debug_ui::context_menu(
                        crate::refactor::context_menu(menu),
                    ));
                    match state.upgrade() {
                        Some(s) => gpui_kit::component::input::default_context_menu(
                            menu,
                            s.read(cx).context_menu_capabilities(),
                        ),
                        None => menu,
                    }
                });
            }
            let content = self
                .completion_keys(div(), cx)
                .flex_1()
                .min_h_0()
                .relative()
                .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    // A click stops a sliced Vim run first, where it was (ADR 1273).
                    this.vim_pointer_down(window, cx);
                    let taken = match ev.button {
                        MouseButton::Left => this.gutter_press(ev, cx),
                        MouseButton::Right => {
                            this.test_menu_press(ev, cx) || this.debug_gutter_menu(ev, window, cx)
                        }
                        _ => false,
                    };
                    if taken {
                        cx.stop_propagation();
                    }
                }))
                // The debugger's gutter hover (DBG-10) and the macro viewer's source hover
                // (C-18, only while it marks this file).
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                    this.debug_hover(ev, cx);
                    if this.macro_watching_active() {
                        this.macro_mouse_move(ev.position, cx);
                    }
                }))
                .child(self.blame_inset(ix, editor.into_any_element()))
                .children(self.blame_column(ix, &state, cx))
                .children(self.debug_overlay(cx))
                .children(self.live_overlay(cx))
                .children(self.test_menu_overlay(cx))
                // Painted after the editor: outside insert mode its text is Vim's keys.
                .children(self.vim_input_overlay(&state, cx))
                // A click anywhere in the window stops a sliced Vim run (ADR 1290).
                .children(self.vim_click_guard(cx))
                .when(dragging, |d| d.children(self.drop_zones(gid, cx)));
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.breadcrumbs.clone())
                .children(conflict.map(|title| self.render_conflict(title, cx)))
                .child(content)
                .children(self.vim_cmdline(cx))
                .when(crate::perf_edit::active(), |d| {
                    // Painted after the editor: the end of the frame's editor paint (ADR 0153).
                    let path = active_path.clone();
                    d.child(
                        canvas(
                            |_, _, _| {},
                            move |_, _, _, _| crate::perf_edit::painted(Some(&path)),
                        )
                        .absolute()
                        .size_0(),
                    )
                })
                .into_any_element()
        } else {
            let crumbs = super::breadcrumbs::static_bar(tab.display_path.clone(), cx);
            if crate::perf_edit::active() {
                crate::perf_edit::group_rendered();
            }
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(crumbs)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .capture_any_mouse_down(cx.listener(
                            move |this, ev: &MouseDownEvent, window, cx| {
                                this.press_unfocused(gid, ev, window, cx)
                            },
                        ))
                        // Blame in every view of a blamed file (ADR 0937): the owner's
                        // and the mirrors', one blame per file.
                        .child(self.blame_inset(ix, editor.into_any_element()))
                        .children(self.blame_column(ix, &state, cx))
                        .when(dragging, |d| d.children(self.drop_zones(gid, cx))),
                )
                .into_any_element()
        };
        let _ = window;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .child(strip)
            .child(body)
            .into_any_element()
    }

    /// While a tab is dragged: the group's drop zones (its middle, and a band along each
    /// edge for a new group on that side), each showing where the tab would go.
    fn drop_zones(&self, gid: GroupId, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = *crate::design::colors(cx);
        let tint = p.accent.opacity(DROP_ALPHA);
        let edge = p.accent;
        let zone = |z: Zone, name: &'static str, cx: &mut Context<Self>| {
            let group = SharedString::new_static(name);
            // The band the pointer must be in.
            let band = div()
                .id(name)
                .absolute()
                .group(group.clone())
                .map(|d| match z {
                    Zone::Center => d.inset_0(),
                    Zone::Edge(Dir::Left) => d.left_0().top_0().bottom_0().w(relative(EDGE)),
                    Zone::Edge(Dir::Right) => d.right_0().top_0().bottom_0().w(relative(EDGE)),
                    Zone::Edge(Dir::Up) => d.left_0().right_0().top_0().h(relative(EDGE)),
                    Zone::Edge(Dir::Down) => d.left_0().right_0().bottom_0().h(relative(EDGE)),
                })
                // An edge band is over the middle one: it alone lights up and takes the drop.
                .when(z != Zone::Center, |d| d.occlude())
                .on_drop(cx.listener(move |this, d: &TabDrag, window, cx| {
                    this.drop_tab(d, gid, z, None, window, cx)
                }));
            // The preview: half the group for an edge (where the new group goes), all of it
            // for the middle. A child of the band, so it lights up with it.
            let half = relative(1.0 / EDGE / 2.0);
            // Transparent until its band is under the dragged tab. GPUI applies a
            // group drag-over style only to an element with a hitbox: the empty hover
            // style gives it one (it takes no events).
            let preview = div()
                .absolute()
                .hover(|s| s)
                .border_color(transparent_black())
                .group_drag_over::<TabDrag>(group, move |s| s.bg(tint).border_color(edge))
                .map(|d| match z {
                    Zone::Center => d.inset_0().border_2(),
                    Zone::Edge(Dir::Left) => d.left_0().top_0().bottom_0().w(half).border_r_2(),
                    Zone::Edge(Dir::Right) => d.right_0().top_0().bottom_0().w(half).border_l_2(),
                    Zone::Edge(Dir::Up) => d.left_0().right_0().top_0().h(half).border_b_2(),
                    Zone::Edge(Dir::Down) => d.left_0().right_0().bottom_0().h(half).border_t_2(),
                });
            band.child(preview).into_any_element()
        };
        vec![
            zone(Zone::Center, "drop-center", cx),
            zone(Zone::Edge(Dir::Left), "drop-left", cx),
            zone(Zone::Edge(Dir::Right), "drop-right", cx),
            zone(Zone::Edge(Dir::Up), "drop-up", cx),
            zone(Zone::Edge(Dir::Down), "drop-down", cx),
        ]
    }

    /// One tab of group `gid` (U-01, ADR 0453): flat on the panel colour, the active one on
    /// the editor's colour, with the accent underline in the focused group only (the
    /// focused-group indicator, ADR 0774); a pin for pinned tabs; the close button on hover
    /// standing in for the unsaved dot. Drag to move it; right-click for its menu.
    fn render_tab(
        &self,
        gid: GroupId,
        eix: usize,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        use crate::design::{self, TypeScale as _, icon, radius, size, space};
        let g = self.groups.get(gid).expect("rendering an existing group");
        let t = &g.tabs[eix];
        let tab = self.doc_ix(t.doc).map(|ix| &self.tabs[ix]);
        let (title, dirty, read_only, deleted, conflict) = match tab {
            Some(tab) => (
                tab.title.clone(),
                tab.dirty,
                tab.read_only,
                tab.deleted,
                tab.conflict.is_some(),
            ),
            None => (SharedString::new_static(""), false, false, false, false),
        };
        let pinned = t.pinned;
        let p = *design::colors(cx);
        let active = g.active == eix;
        let group: SharedString = SharedString::from(format!("tab-{gid}-{eix}"));
        let (hover, pressed) = (p.hover, p.pressed);
        let drag = TabDrag {
            from: gid,
            view: t.state.entity_id(),
            title: title.clone(),
        };
        let _ = drag.from;
        let weak = cx.entity().downgrade();
        div()
            .id(("tab", eix))
            .group(group.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S1_5)
            .h_full()
            .pl(space::S3)
            .pr(space::S1_5)
            .text_ui()
            .border_r_1()
            .border_color(p.border)
            .cursor_pointer()
            .child(
                Icon::new(IconName::File)
                    .size(icon::SM)
                    .text_color(if active && focused {
                        p.link
                    } else {
                        p.text_subtle
                    }),
            )
            .when(active, |d| {
                d.bg(p.editor)
                    .text_color(if focused { p.text } else { p.text_muted })
                    .when(focused, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(size::INDICATOR)
                                .bg(p.accent),
                        )
                    })
            })
            .when(!active, |d| {
                d.text_color(p.text_muted).hover(move |s| s.bg(hover))
            })
            .child(
                div()
                    .child(title.clone())
                    .when(read_only, |d| d.italic())
                    .when(deleted, |d| d.line_through().text_color(p.text_subtle)),
            )
            .when(conflict, |d| {
                d.child(
                    Icon::new(IconName::TriangleAlert)
                        .size(icon::SM)
                        .text_color(p.warning),
                )
            })
            .child(
                div()
                    .id(("tab-close", eix))
                    .size(size::ICON_BUTTON_SM)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius::SM)
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(pressed))
                    .map(|d| {
                        if pinned {
                            // A pin instead of the close button (its click unpins).
                            d.child(
                                Icon::new(gpui_kit::assets::IconName::Pin)
                                    .size(icon::SM)
                                    .text_color(p.text_muted),
                            )
                            .tooltip(|window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new("Unpin Tab")
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(gi) = this.groups.ix(gid) {
                                        this.groups.list[gi].active = eix;
                                        this.show_entry(gid, eix, window, cx);
                                        this.toggle_pin(window, cx);
                                    }
                                },
                            ))
                        } else {
                            d.child(
                                div()
                                    .when(dirty, |d| {
                                        d.group_hover(group.clone(), |s| s.invisible()).child(
                                            div()
                                                .size(size::DOT)
                                                .rounded(radius::FULL)
                                                .bg(p.text_muted),
                                        )
                                    })
                                    .when(!dirty, |d| {
                                        d.invisible().group_hover(group.clone(), |s| s.visible())
                                    }),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .invisible()
                                    .group_hover(group.clone(), |s| s.visible())
                                    .child(Icon::new(IconName::Close).size(icon::SM)),
                            )
                            // Built when shown (the strip redraws while typing).
                            .tooltip(|window, cx| {
                                let t = format!(
                                    "Close Tab ({})",
                                    crate::actions::shortcut_label("Ctrl+W")
                                );
                                gpui_kit::component::tooltip::Tooltip::new(t).build(window, cx)
                            })
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_entry(gid, eix, false, window, cx);
                                },
                            ))
                        }
                    }),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                if ev.is_middle_click() {
                    this.close_entry(gid, eix, false, window, cx);
                } else {
                    this.show_entry(gid, eix, window, cx);
                }
            }))
            .on_drag(drag, |d, _, _, cx| {
                let title = d.title.clone();
                cx.new(|_| TabDragView { title })
            })
            .drag_over::<TabDrag>(move |s, _, _, _| s.bg(hover))
            .on_drop(cx.listener(move |this, d: &TabDrag, window, cx| {
                this.drop_tab(d, gid, Zone::Center, Some(eix), window, cx)
            }))
            .context_menu(move |menu: PopupMenu, _, _| {
                let item = |label: &'static str, cmd: TabCmd| -> PopupMenuItem {
                    let weak = weak.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        weak.update(cx, |this, cx| this.tab_command(cmd, gid, eix, window, cx))
                            .ok();
                    })
                };
                menu.item(item("Close", TabCmd::Close))
                    .item(item("Close Other Tabs", TabCmd::CloseOthers))
                    .item(item("Close Tabs to the Left", TabCmd::CloseLeft))
                    .item(item("Close Tabs to the Right", TabCmd::CloseRight))
                    .separator()
                    .item(item(
                        if pinned { "Unpin Tab" } else { "Pin Tab" },
                        TabCmd::Pin,
                    ))
                    .separator()
                    .item(item("Split Right", TabCmd::SplitRight))
                    .item(item("Split Down", TabCmd::SplitDown))
                    .separator()
                    .item(item("Copy Path", TabCmd::CopyPath))
            })
    }

    /// Perf driver: whether every view of `path` has the owner's text, and how many views
    /// it has (ADR 0772's check, after the keystrokes).
    pub(crate) fn perf_views_in_sync(&self, path: &Path, cx: &App) -> (bool, usize) {
        let Some(t) = self.tabs.iter().find(|t| t.path == path) else {
            return (true, 0);
        };
        let owner = t.state.read(cx).text();
        let same = t.mirrors.iter().all(|m| m.state.read(cx).text() == owner);
        (same, 1 + t.mirrors.len())
    }

    /// Perf driver (`IRIDIS_PERF_GROUPS`, ADR 0784): splits right with the active file
    /// until there are `n` groups.
    pub(crate) fn perf_ensure_groups(
        &mut self,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for _ in 0..n {
            if self.groups.len() >= n || self.active.is_none() {
                break;
            }
            self.split(Dir::Right, None, window, cx);
        }
        cx.emit(EditorsEvent::SessionChanged);
    }

    /// Perf driver (ADR 0784): `n` groups side by side, the first showing `path` (focused),
    /// the others showing `others` in turn, or `path` too when `others` is empty.
    pub(crate) fn perf_groups(
        &mut self,
        n: usize,
        path: &Path,
        others: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.path == path) else {
            return;
        };
        self.activate(ix, window, cx);
        let first = self.groups.focused;
        for k in 1..n {
            let last = *self.groups.layout.leaves().last().expect("one group");
            let new = self.groups.alloc();
            self.groups.layout.split(last, Dir::Right, new);
            self.groups.list.push(Group::new(new));
            match others
                .get(k - 1)
                .and_then(|o| self.tabs.iter().position(|t| t.path == *o))
            {
                Some(oix) => {
                    let doc = self.tabs[oix].doc;
                    if let Some(eix) = self.groups.get(first).and_then(|g| g.find(doc)) {
                        self.move_entry(first, eix, new, None, window, cx);
                    }
                }
                None => {
                    let eix = self.add_view(new, ix, Some(0), window, cx);
                    self.show_entry(new, eix, window, cx);
                }
            }
        }
        self.groups.layout.equalize();
        if let Some(eix) = self
            .groups
            .get(first)
            .and_then(|g| g.find(self.tabs[ix].doc))
        {
            self.show_entry(first, eix, window, cx);
        }
        cx.notify();
    }

    /// A path in the focused group, for `:sp file` (relative to the project).
    pub(super) fn resolve_path(&self, p: &str) -> PathBuf {
        let path = Path::new(p);
        match (&self.root, path.is_absolute()) {
            (Some(root), false) => root.join(path),
            _ => path.to_path_buf(),
        }
    }
}

/// Applies one of the owner's edits to a mirror `s` (the same text before it): the text
/// changes, the mirror's selections move with it, and its viewport stays on the same
/// lines (an edit above it shifts the scroll by the lines it added or removed).
fn follow_edit(
    s: &mut EditorState,
    start: usize,
    old_end: usize,
    text: &str,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    const LT: ide_doc::ropey::LineType = ide_doc::ropey::LineType::LF;
    let sels = s.selections();
    let y = s.scroll_y_f64();
    let rows = match s.line_height() {
        Some(lh) if s.display_map().folded_ranges().is_empty() && old_end <= s.text().len() => {
            let lh = f64::from(f32::from(lh));
            let rope = s.text();
            let line = rope.byte_to_line_idx(start, LT);
            let top = (-y / lh).floor().max(0.0) as usize;
            (line < top).then(|| {
                let old = rope.byte_to_line_idx(old_end, LT) - line;
                let new = text.bytes().filter(|b| *b == b'\n').count();
                (new as f64 - old as f64) * lh
            })
        }
        _ => None,
    };
    s.set_selected_range(start..old_end, cx);
    s.replace(SharedString::from(text.to_owned()), window, cx);
    let delta = text.len() as isize - (old_end - start) as isize;
    let end = start + text.len();
    let map = |o: usize| -> usize {
        if o <= start {
            o
        } else if o >= old_end {
            (o as isize + delta).max(0) as usize
        } else {
            end
        }
    };
    s.set_selections(
        sels.into_iter()
            .map(|(r, rev)| (map(r.start)..map(r.end), rev))
            .collect(),
        cx,
    );
    s.set_scroll_y_f64(y - rows.unwrap_or(0.0), cx);
}
