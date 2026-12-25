//! Vim mode in the editor (V-01; ADRs 0670-0689): the GPUI side of [`crate::vim`].
//!
//! - **Keys.** While Vim mode is on, an App keystroke interceptor (it runs before key
//!   bindings and text input) hands the focused editor's keys to the engine and stops them
//!   there. Keys the engine does not take ([`Vim::wants`]: Cmd/Alt chords, F-keys, the Ctrl
//!   keys normal mode leaves to the IDE) and ordinary typing in insert mode
//!   ([`Vim::passthrough`]) are not touched, so the IDE's shortcuts, the completion menu,
//!   snippets and the debugger keys work as with Vim off, and typing costs the same. With
//!   Vim off no interceptor is registered at all.
//! - **Effects.** Each step's effects are applied to the editor at once: edits through the
//!   editor's own `replace` (one undo step each), the caret and visual selections (block
//!   mode as one selection per line), undo and redo through the editor's actions, and
//!   [`Effect::Collapse`] by undoing back to the text before the change and redoing it as
//!   one edit, so one Vim change is one step in the editor's undo (ADR 0672). The adapter
//!   counts the undo steps the editor records ([`vim::events::Steps`]), so a collapse
//!   undoes the change's own steps and no more (hardening AO, ADR 1420).
//! - **Looks.** Normal mode draws a block cursor (a filled range over the character),
//!   search matches are filled, the status bar shows the mode, pending keys and `recording
//!   @q`, and the command line (`:`, `/`, `?`) is a strip under the editor.

use std::cell::Cell;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{
    EditorState, InputEditsEvent, MoveDown, MoveUp, RangeDecoration, RangeDecorationCollection,
    RangeDecorationStyle, Redo, ShowCompletions, Undo,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_doc::Rope;

use super::groups::Dir;
use super::vim_input::{TextRoute, VimInput};
use super::{Editors, EditorsEvent};
use crate::vim::keys::{Code, Mods};
use crate::vim::text::Text;
use crate::vim::textobj::Syntax;
use crate::vim::{self, Ctx, Effect, ExEffect, Key, Mode, Scroll, Status, View, Vim};

/// Vim mode on or off: the `editor.vim` setting, the palette toggle and the first-run
/// sheet's switch write it; the workspace observes it and turns the editor's Vim on or off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VimSetting(pub bool);

impl Global for VimSetting {}

/// The Vim lines of `keymap.txt` (`nmap …`, `let mapleader …`), kept by `keymap::apply`.
#[derive(Clone, Debug, Default)]
pub struct VimKeymap(pub Vec<String>);

impl Global for VimKeymap {}

thread_local! {
    /// A key the engine handed back is being dispatched again: let it through.
    static BYPASS: Cell<bool> = const { Cell::new(false) };
}

/// The most keystrokes kept to hand back unchanged.
const RECENT_KEYS: usize = 16;
/// Search matches are drawn this many lines around the visible ones.
const HIGHLIGHT_MARGIN: usize = 60;
/// At most this many search matches drawn.
const HIGHLIGHT_CAP: usize = 2_000;
/// The block cursor's fill over the character (normal mode).
const BLOCK_CURSOR_ALPHA: f32 = 0.45;
/// A search match's fill.
const MATCH_ALPHA: f32 = 0.35;
/// The steps one keystroke may take (a runaway macro stops here).
const MAX_STEPS: usize = 200_000;
/// The steps after the cap for the interrupted run to end what it was doing.
const STOP_STEPS: usize = 64;
/// While keys run, the clock is read every this many engine steps.
const SLICE_CHECK: usize = 64;
/// How long keys run in one go before the window takes the input typed meanwhile and paints
/// (a long macro, a counted `.`; hardening U, ADR 1228). A short run ends well within it.
const SLICE: Duration = Duration::from_millis(8);
/// The longest slice: a slice is as long as the pause before it (a frame, the input), so a
/// long run gets at least half the time on a loaded machine, up to this.
const SLICE_MAX: Duration = Duration::from_millis(100);
/// The pause before the next slice, so the input and a frame come first.
const SLICE_PAUSE: Duration = Duration::from_millis(1);
/// What the user is told when a macro reaches [`MAX_STEPS`] (ADR 1195).
const RUNAWAY: &str = vim::RUNAWAY_MACRO;
/// What the user is told when a click stops a sliced run (ADRs 1273, 1290), as for Esc.
const INTERRUPTED: &str = "Macro interrupted";

/// Vim mode's state in the editor area.
#[derive(Default)]
pub(super) struct VimKeys {
    vim: Option<Box<Vim>>,
    intercept: Option<Subscription>,
    /// The editor the engine's state belongs to.
    buffer: Option<EntityId>,
    /// The editor events still to come from edits the adapter made, in order: the engine's
    /// own, its undos and redos, and a collapse's or the line-ending check's to pass over
    /// (ADRs 1271, 1291).
    expect: vim::events::Expect,
    /// The undo steps the editor has recorded, as the adapter counts them, with where the
    /// change in progress and a macro run began (hardening AO, ADR 1420).
    steps: vim::events::Steps,
    /// After `<C-o>gd`: the editor, caret and text Go to Definition's answer would land on.
    /// Once the caret or the text there changes, the answer has landed (or never will), and a
    /// later tab switch is not the command's (hardening AO, ADR 1422).
    definition_at: Option<(EntityId, usize, Rope)>,
    /// Engine steps since the queue was last empty: a run sliced over frames keeps its cap
    /// (ADR 1228).
    run_steps: usize,
    /// The next slice of a long run is scheduled.
    resume: bool,
    /// When the last slice paused, and the length of the next (zero: [`SLICE`]).
    paused: Option<Instant>,
    slice: Duration,
    /// Keystrokes recently fed, to hand back unchanged.
    recent: VecDeque<(Key, Keystroke)>,
    timer: Option<Task<()>>,
    cursor_deco: Option<(EntityId, RangeDecorationCollection)>,
    search_deco: Option<(EntityId, RangeDecorationCollection)>,
    highlight: Option<vim::Highlight>,
    /// What the decorations were last drawn for (editor, caret, mode, text length, first
    /// visible line): the caret observer repaints only when it changed.
    painted: Option<(EntityId, usize, Mode, usize, usize)>,
    status: Option<Status>,
    /// Where platform text goes ([`VimInput`]; ADR 1133), set after every key.
    route: Rc<Cell<TextRoute>>,
}

/// Where platform text input goes in `mode`.
fn route_for(mode: Mode) -> TextRoute {
    match mode {
        Mode::Insert => TextRoute::Editor,
        Mode::Replace => TextRoute::Replace,
        Mode::Cmdline(_) => TextRoute::Cmdline,
        Mode::Normal | Mode::Visual(_) => TextRoute::Keys,
    }
}

/// Whether text an input method commits in `mode` goes to the editor's own input handler
/// (the Vim test simulator routes its input method's text the same way).
#[cfg(test)]
pub(crate) fn vim_text_to_editor(mode: Mode) -> bool {
    route_for(mode) == TextRoute::Editor
}

/// The Ctrl keys keymap.txt binds to IDE actions with one keystroke (`ctrl-w CloseTab`;
/// `secondary-` is Ctrl off macOS): Vim leaves them to the IDE (VIM-12, ADR 1134).
pub fn user_ctrl_keys(entries: &[crate::keymap::Entry]) -> Vec<char> {
    let mut out = Vec::new();
    for e in entries {
        if e.action.is_none() || e.keys.contains(' ') {
            continue;
        }
        let k = e.keys.as_str();
        let rest = k.strip_prefix("ctrl-").or_else(|| {
            (!cfg!(target_os = "macos"))
                .then(|| k.strip_prefix("secondary-"))
                .flatten()
        });
        let Some(rest) = rest else {
            continue;
        };
        let mut it = rest.chars();
        if let (Some(c), None) = (it.next(), it.next())
            && !out.contains(&c)
        {
            out.push(c);
        }
    }
    out
}

/// keymap.txt's Ctrl keys for IDE actions, kept by `keymap::apply` (ADR 1134).
#[derive(Clone, Debug, Default)]
pub struct UserCtrlKeys(pub Vec<char>);

impl Global for UserCtrlKeys {}

impl Editors {
    /// Applies keymap.txt's Vim lines again (the Neovim import saved them): the mappings,
    /// the leader and the options start from the defaults, so a removed line is gone too.
    /// Registers, marks and the mode stay.
    pub fn reload_vim_keymap(&mut self, cx: &mut Context<Self>) {
        let Some(vim) = self.vim.vim.as_mut() else {
            return;
        };
        let lines = cx
            .try_global::<VimKeymap>()
            .map(|k| k.0.clone())
            .unwrap_or_default();
        let actions: Vec<&str> = cx
            .all_action_names()
            .iter()
            .map(|n| n.strip_prefix("iridis::").unwrap_or(n))
            .collect();
        vim.options = Default::default();
        for e in apply_keymap(vim, &lines, &actions) {
            log::warn!("{}: {e}", crate::keymap::FILE);
        }
        let ctrl = cx
            .try_global::<UserCtrlKeys>()
            .map(|k| k.0.clone())
            .unwrap_or_default();
        vim.set_ide_ctrl(ctrl);
        cx.notify();
    }

    /// Turns Vim mode on or off (the keymap's Vim lines apply when it turns on).
    pub fn set_vim(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.vim.vim.is_some() {
            return;
        }
        if !on {
            self.clear_vim_decorations(cx);
            self.vim.route.set(TextRoute::Editor);
            self.vim = VimKeys::default();
            cx.emit(EditorsEvent::VimStatus(None));
            cx.notify();
            return;
        }
        let mut vim = Box::new(Vim::new());
        let lines = cx
            .try_global::<VimKeymap>()
            .map(|k| k.0.clone())
            .unwrap_or_default();
        let actions: Vec<&str> = cx
            .all_action_names()
            .iter()
            .map(|n| n.strip_prefix("iridis::").unwrap_or(n))
            .collect();
        for e in apply_keymap(&mut vim, &lines, &actions) {
            log::warn!("{}: {e}", crate::keymap::FILE);
        }
        let ctrl = cx
            .try_global::<UserCtrlKeys>()
            .map(|k| k.0.clone())
            .unwrap_or_default();
        vim.set_ide_ctrl(ctrl);
        self.vim.route.set(route_for(vim.mode()));
        self.vim.vim = Some(vim);
        let weak = cx.entity().downgrade();
        self.vim.intercept = Some(cx.intercept_keystrokes(move |ev, window, cx| {
            if BYPASS.with(Cell::get) {
                return;
            }
            if let Some(this) = weak.upgrade() {
                this.update(cx, |this, cx| this.vim_keystroke(ev, window, cx));
            }
        }));
        self.vim_refresh(cx);
    }

    /// Whether Vim mode is on.
    pub fn vim_on(&self) -> bool {
        self.vim.vim.is_some()
    }

    /// Text the platform typed into the editor outside insert mode (a dead key's or an
    /// input method's commit): keys for the engine, not text (ADR 1133).
    pub(super) fn vim_text_input(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.active else {
            return;
        };
        let id = self.tabs[ix].state.entity_id();
        if self.vim.buffer != Some(id) {
            self.vim_switch(id);
        }
        let Some(vim) = self.vim.vim.as_mut() else {
            return;
        };
        if vim.mode() == Mode::Insert && !self.vim.resume {
            // The mode changed since the frame: the editor types it after all. While a run is
            // sliced the text goes to the engine instead, after the run's keys, as typed keys
            // do (ADR 1273).
            let state = self.tabs[ix].state.clone();
            state.update(cx, |s, cx| {
                gpui_kit::EntityInputHandler::replace_text_in_range(s, None, text, window, cx)
            });
            return;
        }
        if vim.feed_text(text) {
            self.vim_run(window, cx);
        }
    }

    /// Registered after the editor's own input handler while Vim is outside insert mode
    /// (the last one registered is the platform's): text there becomes keys (ADR 1133).
    pub(super) fn vim_input_overlay(
        &self,
        state: &Entity<EditorState>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let vim = self.vim.vim.as_ref()?;
        // Also in insert mode while a run is sliced: an input method's commit is then keys
        // queued after the run, not text put in ahead of the rest of it (ADR 1273).
        if route_for(vim.mode()) == TextRoute::Editor && !self.vim.resume {
            return None;
        }
        let state = state.clone();
        let editors = cx.entity().downgrade();
        let route = self.vim.route.clone();
        Some(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let fh = state.read(cx).focus_handle(cx);
                    window.handle_input(
                        &fh,
                        VimInput {
                            inner: ElementInputHandler::new(bounds, state.clone()),
                            editors: editors.clone(),
                            route: route.clone(),
                        },
                        cx,
                    );
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }

    fn vim_keystroke(&mut self, ev: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Any key the user types, Vim's or the IDE's (a tab switch shortcut): a tab switch
        // from here on is not `<C-o>`'s command's (hardening AO, ADR 1422).
        self.vim_ctrl_o_wait_over();
        let Some(ix) = self.active else {
            return;
        };
        let state = self.tabs[ix].state.clone();
        if !state.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        self.vim_forget_stale_events();
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let mods = Mods {
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
            cmd: m.platform,
        };
        let Some(key) = Key::from_gpui(&ks.key, ks.key_char.as_deref(), mods) else {
            return;
        };
        if self.vim.buffer != Some(state.entity_id()) {
            self.vim_switch(state.entity_id());
        }
        let menu_open = state.read(cx).completion_menu_state().open;
        let Some(vim) = self.vim.vim.as_mut() else {
            return;
        };
        // The completion menu has the keys while it is open in normal mode (Ctrl+Space),
        // and the cursor keys while it is open in insert mode.
        if menu_open
            && (!matches!(vim.mode(), Mode::Insert | Mode::Replace)
                || matches!(key.code, Code::Up | Code::Down | Code::Left | Code::Right))
        {
            return;
        }
        if vim.mode() == Mode::Insert && vim.passthrough(key, state.read(cx).text()) {
            return;
        }
        if !vim.wants(key) {
            return;
        }
        cx.stop_propagation();
        vim.feed(key);
        if self.vim.recent.len() == RECENT_KEYS {
            self.vim.recent.pop_front();
        }
        self.vim.recent.push_back((key, ks.clone()));
        self.vim_run(window, cx);
    }

    /// The events of the adapter's edits all come when the update that made them ends: what
    /// is still expected when new input starts never came (an undo with nothing to undo), and
    /// would swallow the next edit's event (ADR 1271).
    fn vim_forget_stale_events(&mut self) {
        let n = self.vim.expect.clear();
        if n > 0 {
            log::debug!("vim: {n} expected editor event(s) never came");
        }
    }

    /// The events of the edits made so far are queued ahead of a deferred call: when it runs
    /// they have all come, so what is still expected from them never will, and goes then,
    /// before an IDE edit landing after the keys (a format on save, a reload) could take its
    /// place (hardening AB, ADR 1292). Edits made later (the line-ending check's, while those
    /// events are handled) keep what they expect.
    fn vim_forget_unsent_events(&mut self, cx: &mut Context<Self>) {
        let mark = self.vim.expect.mark();
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                let n = this.vim.expect.forget_before(mark);
                if n > 0 {
                    log::debug!("vim: {n} expected editor event(s) never came");
                }
                this.vim_update_over(cx);
            })
            .ok();
        });
    }

    /// The update that ran keys is over, its deferred actions too (`window.dispatch_action`
    /// defers, and this runs after them): a `<C-o>` command that opened no tab by now and
    /// waits for nothing is done, so a later tab switch starts in normal mode. One that
    /// waits (`:e` of a file still loading, Go to Definition's answer) keeps the insert for
    /// the switch it makes (hardening AO, ADR 1422).
    fn vim_update_over(&mut self, cx: &App) {
        let Some(v) = self.vim.vim.as_mut() else {
            return;
        };
        v.run_over();
        if v.ctrl_o_awaits_definition() {
            if let Some(ix) = self.active {
                let state = &self.tabs[ix].state;
                let s = state.read(cx);
                self.vim.definition_at = Some((state.entity_id(), s.cursor(), s.text().clone()));
            }
        } else {
            self.vim.definition_at = None;
        }
    }

    /// The user typed or clicked: what `<C-o>`'s command waited for is no longer its.
    fn vim_ctrl_o_wait_over(&mut self) {
        self.vim.definition_at = None;
        if let Some(v) = self.vim.vim.as_mut() {
            v.ctrl_o_wait_over();
        }
    }

    /// Effects of a sync (a caret the editor moved, a tab switched to): the caret, and where
    /// a change it began starts in the editor's undo history (ADR 1420).
    fn vim_sync_effects(
        &mut self,
        state: &Entity<EditorState>,
        effects: Vec<Effect>,
        cx: &mut Context<Self>,
    ) {
        for e in effects {
            match e {
                Effect::Cursor(c) => state.update(cx, |s, cx| s.set_selected_range(c..c, cx)),
                Effect::Begin(scope) => self.vim.steps.begin(scope),
                _ => {}
            }
        }
    }

    /// Whether the tab of `state` is read-only (the engine then makes no edit; ADR 1421).
    fn vim_read_only(&self, state: &Entity<EditorState>) -> bool {
        let id = state.entity_id();
        self.tabs
            .iter()
            .any(|t| t.read_only && t.state.entity_id() == id)
    }

    /// The active editor changed: the engine starts over in normal mode there.
    fn vim_switch(&mut self, id: EntityId) {
        self.vim.buffer = Some(id);
        // Another editor's undo history.
        self.vim.steps.reset();
        self.vim.definition_at = None;
        self.vim.run_steps = 0;
        self.vim.slice = Duration::ZERO;
        if let Some(v) = self.vim.vim.as_mut() {
            v.reset();
        }
        self.vim.highlight = None;
        self.vim.painted = None;
    }

    /// Steps the engine until its queue is empty, applying each step's effects. A run longer
    /// than [`SLICE`] (a macro of thousands of steps) goes on in the next frame, so keys typed
    /// meanwhile arrive (Esc and Ctrl+C interrupt it) and the window paints; the step cap
    /// counts the whole run (hardening U, ADR 1228).
    fn vim_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active else {
            return;
        };
        self.vim_forget_stale_events();
        let state = self.tabs[ix].state.clone();
        let buffer = state.entity_id().as_u64();
        let t0 = Instant::now();
        let slice = self.vim.slice.max(SLICE);
        let mut ran = 0;
        loop {
            let step = self.vim.run_steps;
            if step >= MAX_STEPS + STOP_STEPS {
                break;
            }
            if step == MAX_STEPS
                && let Some(vim) = self.vim.vim.as_mut()
            {
                // A macro that never fails (`qaqqa…@aq@a`): end it, so the keys typed next
                // run instead of queueing behind it (hardening R, ADR 1195).
                vim.interrupt(RUNAWAY);
            }
            if ran > 0 && ran % SLICE_CHECK == 0 && t0.elapsed() >= slice {
                self.vim_resume_later(window, cx);
                self.vim_settle(&state, cx);
                self.vim_after(&state, window, cx);
                self.vim_forget_unsent_events(cx);
                return;
            }
            let effects = {
                let s = state.read(cx);
                let text = s.text().clone();
                let cursor = s.cursor();
                let view = s
                    .visible_row_range()
                    .map(|r| View {
                        top: r.start,
                        bottom: r.end.saturating_sub(1).max(r.start),
                    })
                    .unwrap_or(View { top: 0, bottom: 30 });
                let tab = &self.tabs[ix];
                let parse = tab.parse.as_ref().map(|p| p.borrow());
                let syn = parse
                    .as_ref()
                    .filter(|p| !p.partial && !p.file.is_interpolated())
                    .map(|p| vim::syntax::Parsed::checked(&p.file, &text));
                let app: &App = cx;
                let clip = || app.read_from_clipboard().and_then(|c| c.text());
                let root = self.root.clone();
                let paths = move |typed: &str| complete_paths(root.as_deref(), typed);
                let ctx = Ctx {
                    text: &text,
                    cursor,
                    view,
                    syntax: syn.as_ref().map(|s| s as &dyn Syntax),
                    native_insert: true,
                    clipboard: &clip,
                    buffer,
                    dirty: tab.dirty,
                    elixir: tab.lang.is_elixir(),
                    heex: tab.lang.is_heex(),
                    paths: &paths,
                    read_only: tab.read_only,
                };
                let Some(vim) = self.vim.vim.as_mut() else {
                    return;
                };
                vim.step(&ctx)
            };
            let Some(effects) = effects else {
                break;
            };
            ran += 1;
            self.vim.run_steps += 1;
            for e in effects {
                self.vim_apply(ix, &state, e, window, cx);
                if self.active != Some(ix) {
                    // A command switched or closed the tab.
                    self.vim.run_steps = 0;
                    self.vim.slice = Duration::ZERO;
                    self.vim_refresh(cx);
                    self.vim_forget_unsent_events(cx);
                    return;
                }
            }
        }
        self.vim.run_steps = 0;
        self.vim.slice = Duration::ZERO;
        self.vim_settle(&state, cx);
        self.vim_after(&state, window, cx);
        self.vim_forget_unsent_events(cx);
    }

    /// A mouse button went down in an editor (from the editor area's capture listener, so
    /// before the editor moves the caret) or anywhere else in the window ([`Self::vim_click_guard`]:
    /// a panel's jump comes of a click there): a sliced run still going stops, as Esc stops
    /// it, where it was; then the click lands. Vim reads a click as a key typed after the
    /// macro; here the window is live while the run goes on, and the rest of a run going on at
    /// the clicked place edits text the macro never pointed at (hardening Z, ADR 1273; AB, ADR
    /// 1290). Scrolling is not a click and leaves the run alone.
    pub(super) fn vim_pointer_down(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A click is the user's: a tab switch it makes is not `<C-o>`'s command's
        // (hardening AO, ADR 1422).
        self.vim_ctrl_o_wait_over();
        if !self.vim.resume {
            return;
        }
        let Some(vim) = self.vim.vim.as_mut() else {
            return;
        };
        if !vim.replay_queued() {
            return;
        }
        vim.interrupt(INTERRUPTED);
        self.vim_run(window, cx);
        // The run's Undo and Redo are actions, and an action stops the event it runs in: the
        // click must still reach the editor.
        cx.propagate();
    }

    /// While Vim is on, a mouse button going down anywhere in the window (a panel, a tab, the
    /// status bar) stops a sliced run before the click lands, as one in the editor does: a
    /// panel's jump comes of such a click (hardening AB, ADR 1290). One listener per editor
    /// area; a flag test per mouse-down while no run is sliced.
    pub(super) fn vim_click_guard(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.vim.vim.as_ref()?;
        let editors = cx.entity().downgrade();
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let editors = editors.clone();
                    window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        if let Some(e) = editors.upgrade() {
                            e.update(cx, |e, cx| e.vim_pointer_down(window, cx));
                        }
                    });
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }

    /// Runs the rest of a long run after a pause, once.
    fn vim_resume_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.vim.resume {
            return;
        }
        self.vim.resume = true;
        self.vim.paused = Some(Instant::now());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SLICE_PAUSE).await;
            this.update_in(cx, |this, window, cx| {
                this.vim.resume = false;
                if let Some(at) = this.vim.paused.take() {
                    this.vim.slice = at.elapsed().clamp(SLICE, SLICE_MAX);
                }
                // The run belongs to the editor Vim is in; a switch since started over.
                let active = this.active.map(|ix| this.tabs[ix].state.entity_id());
                if this.vim.vim.is_some() && active.is_some() && this.vim.buffer == active {
                    this.vim_run(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// An edit can join clusters around the caret (deleting what stood between two
    /// regional indicators, or between `\r` and `\n`): the caret goes to the joined
    /// cluster's start before anything is typed into it (hardening R, ADR 1190). Two byte
    /// reads for ASCII text.
    fn vim_settle(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let (text, cursor) = {
            let s = state.read(cx);
            (s.text().clone(), s.cursor())
        };
        if vim::text::Text::new(&text).is_boundary(cursor.min(text.len())) {
            return;
        }
        let read_only = self.vim_read_only(state);
        let Some(vim) = self.vim.vim.as_mut() else {
            return;
        };
        let read_clip = || None;
        let paths = |_: &str| Vec::new();
        let ctx = Ctx {
            text: &text,
            cursor,
            view: View::default(),
            syntax: None,
            native_insert: true,
            clipboard: &read_clip,
            buffer: state.entity_id().as_u64(),
            dirty: false,
            elixir: false,
            heex: false,
            paths: &paths,
            read_only,
        };
        let effects = vim.sync(&ctx);
        self.vim_sync_effects(state, effects, cx);
    }

    fn vim_apply(
        &mut self,
        ix: usize,
        state: &Entity<EditorState>,
        e: Effect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            Effect::Edit { range, text } => {
                // The engine makes none on a read-only tab (ADR 1421); this stays as a guard.
                if self.tabs[ix].read_only {
                    cx.emit(EditorsEvent::Notice("This file is read-only".into()));
                    return;
                }
                if range.is_empty() && text.is_empty() {
                    return;
                }
                self.vim.expect.own();
                let changed = vim::events::changes(state.read(cx).text(), range.clone(), &text);
                self.vim.steps.own(changed);
                state.update(cx, |s, cx| {
                    s.set_selected_range(range, cx);
                    s.replace(text, window, cx);
                });
            }
            Effect::Cursor(c) => state.update(cx, |s, cx| s.set_selected_range(c..c, cx)),
            Effect::Select {
                anchor,
                head,
                kind,
                to_eol,
            } => {
                let sels = vim::engine::visual_selections(
                    state.read(cx).text(),
                    anchor,
                    head,
                    kind,
                    to_eol,
                );
                state.update(cx, |s, cx| s.set_selections(sels, cx));
            }
            Effect::Begin(scope) => self.vim.steps.begin(scope),
            Effect::Collapse { before, cap, scope } => {
                self.vim_collapse(ix, state, before, (cap, scope), window, cx)
            }
            Effect::Undo(n) | Effect::Redo(n) => {
                let undo = matches!(e, Effect::Undo(_));
                let fh = state.read(cx).focus_handle(cx);
                for _ in 0..n.min(10_000) {
                    let before = state.read(cx).text().clone();
                    if undo {
                        fh.dispatch_action(&Undo, window, cx);
                    } else {
                        fh.dispatch_action(&Redo, window, cx);
                    }
                    // Its event comes in order with the engine's own edits (ADR 1291). One
                    // that changed nothing had no step left (the editor keeps no step that
                    // changes nothing), and nor will the rest: one compare, not one per count.
                    if *state.read(cx).text() == before {
                        break;
                    }
                    self.vim.expect.history();
                    if undo {
                        self.vim.steps.undo();
                    } else {
                        self.vim.steps.redo();
                    }
                }
                // The editor's undo selects the text it brings back; in normal mode the
                // caret goes to the change's start instead, or the caret observer would take
                // the selection for a mouse one and enter visual mode (ADR 0952).
                let sel = state.read(cx).selected_range();
                if let Some(c) = history_caret(sel) {
                    state.update(cx, |s, cx| s.set_selected_range(c..c, cx));
                }
            }
            Effect::Action(name) => {
                let full = if name.contains("::") {
                    name
                } else {
                    format!("iridis::{name}")
                };
                match cx.build_action(&full, None) {
                    Ok(a) => window.dispatch_action(a, cx),
                    Err(_) => cx.emit(EditorsEvent::Notice(format!("No action {full}").into())),
                }
            }
            Effect::Ex(x) => self.vim_ex(ix, x, window, cx),
            Effect::Scroll(s) => vim_scroll(state, s, cx),
            Effect::Clipboard(s) => cx.write_to_clipboard(ClipboardItem::new_string(s)),
            Effect::Message(m) | Effect::Error(m) => cx.emit(EditorsEvent::Notice(m.into())),
            Effect::Highlight(h) => {
                self.vim.highlight = h;
                self.vim.painted = None;
            }
            Effect::Native(k) => {
                let ks = self
                    .vim
                    .recent
                    .iter()
                    .rev()
                    .find(|(rk, _)| *rk == k)
                    .map(|(_, ks)| ks.clone())
                    .or_else(|| keystroke_of(k));
                if let Some(ks) = ks {
                    window.defer(cx, move |window, cx| {
                        BYPASS.with(|b| b.set(true));
                        window.dispatch_keystroke(ks, cx);
                        BYPASS.with(|b| b.set(false));
                    });
                }
            }
            Effect::Completion(d) => {
                let open = state.read(cx).completion_menu_state().open;
                if open {
                    state.update(cx, |s, cx| {
                        if d > 0 {
                            s.route_overlay_action(Box::new(MoveDown), window, cx)
                        } else {
                            s.route_overlay_action(Box::new(MoveUp), window, cx)
                        }
                    });
                } else {
                    let fh = state.read(cx).focus_handle(cx);
                    fh.dispatch_action(&ShowCompletions, window, cx);
                }
            }
            Effect::DismissOverlays => state.update(cx, |s, cx| s.dismiss_lsp_overlays(cx)),
        }
    }

    /// One undo step for a change that took several: undo the steps the editor recorded since
    /// the change (or the macro run, `scope`) began, back to `before`, then redo the whole
    /// change as one edit. If `before` is not reached (something else edited meanwhile, or
    /// the count is off), the undos are redone and the steps stay as they are. A change that
    /// ended where it began (text typed and all taken back, Replace mode's `<C-u>`) is no
    /// step: its steps are undone, so `u` next takes back the change before it, not half of
    /// what was typed and deleted (hardening AH, ADR 1356). The undos are the change's own,
    /// counted ([`vim::events::Steps`]): a change that came back to `before` on the way is
    /// undone to its start, and never past it into the changes before it (hardening AO,
    /// ADR 1420).
    fn vim_collapse(
        &mut self,
        ix: usize,
        state: &Entity<EditorState>,
        before: Rope,
        (cap, scope): (usize, vim::events::Scope),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs[ix].read_only {
            return;
        }
        let Some((steps, joined)) = self.vim.steps.span(scope) else {
            log::debug!("vim: collapse with no start in the undo history; steps left");
            return;
        };
        let (fin, cursor) = {
            let s = state.read(cx);
            (s.text().clone(), s.cursor())
        };
        let empty = fin == before;
        let fh = state.read(cx).focus_handle(cx);
        // Each undo that changed the text made an event; one that changed nothing found no
        // step left (the editor keeps 1,000) and made none (hardening AB, ADR 1292).
        let (n, reached) = vim::events::collapse_walk(steps, joined, cap, |w| match w {
            vim::events::Walk::Undo => {
                let prev = state.read(cx).text().clone();
                fh.dispatch_action(&Undo, window, cx);
                *state.read(cx).text() != prev
            }
            vim::events::Walk::AtBefore => *state.read(cx).text() == before,
        });
        for _ in 0..n {
            self.vim.steps.undo();
        }
        if reached && empty {
            self.vim.expect.skip(n);
            state.update(cx, |st, cx| st.set_selected_range(cursor..cursor, cx));
        } else if reached {
            let (s, ea, eb) = vim::diff(&before, &fin);
            let new = fin.slice(s..eb).to_string();
            self.vim.expect.skip(n + 1);
            self.vim.steps.own(true);
            state.update(cx, |st, cx| {
                st.set_selected_range(s..ea, cx);
                st.replace(new, window, cx);
                st.set_selected_range(cursor..cursor, cx);
            });
        } else {
            log::debug!("vim: collapse did not reach the text before the change ({n} undos)");
            let mut redone = 0;
            for _ in 0..n {
                let prev = state.read(cx).text().clone();
                fh.dispatch_action(&Redo, window, cx);
                if *state.read(cx).text() == prev {
                    break;
                }
                redone += 1;
                self.vim.steps.redo();
            }
            self.vim.expect.skip(n + redone);
        }
    }

    fn vim_ex(&mut self, ix: usize, x: ExEffect, window: &mut Window, cx: &mut Context<Self>) {
        let dispatch = |name: &str, window: &mut Window, cx: &mut Context<Self>| {
            if let Ok(a) = cx.build_action(&format!("iridis::{name}"), None) {
                window.dispatch_action(a, cx);
            }
        };
        match x {
            ExEffect::Save => dispatch("Save", window, cx),
            ExEffect::SaveAll => self.vim_save_all(window, cx),
            // `:q` closes this group's view of the file (the file when it is the last).
            ExEffect::Close { force } => self.close_focused_view(force, window, cx),
            ExEffect::SaveClose { if_changed } => {
                if if_changed && !self.tabs[ix].dirty {
                    self.close(ix, window, cx);
                } else {
                    self.save(ix, false, Some(()), window, cx);
                }
            }
            ExEffect::Quit { .. } => dispatch("Quit", window, cx),
            ExEffect::SaveQuitAll => {
                self.vim_save_all(window, cx);
                dispatch("Quit", window, cx);
            }
            ExEffect::Open(p) => {
                let path = self.resolve_path(&p);
                self.open(path, None, window, cx);
            }
            ExEffect::Reload => self.reload(ix, window, cx),
            // Editor groups (B-08; ADR 0780): a Vim window is a group.
            ExEffect::Split { vertical, path } => {
                let dir = if vertical { Dir::Right } else { Dir::Down };
                let path = path.map(|p| self.resolve_path(&p));
                self.split(dir, path, window, cx);
            }
            ExEffect::Window(c) => match c {
                'h' => {
                    self.focus_group_dir(Dir::Left, window, cx);
                }
                'l' => {
                    self.focus_group_dir(Dir::Right, window, cx);
                }
                'k' => {
                    self.focus_group_dir(Dir::Up, window, cx);
                }
                'j' => {
                    self.focus_group_dir(Dir::Down, window, cx);
                }
                'w' => self.focus_group_cycle(1, window, cx),
                'W' => self.focus_group_cycle(-1, window, cx),
                'p' | 't' | 'b' => self.focus_group_special(c, window, cx),
                'q' | 'c' => self.close_focused_view(false, window, cx),
                'o' => self.close_other_groups(window, cx),
                '=' => self.equalize_groups(cx),
                _ => {}
            },
            ExEffect::NextTab => self.cycle(1, window, cx),
            ExEffect::PrevTab => self.cycle(-1, window, cx),
        }
    }

    fn vim_save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| self.tabs[i].dirty)
            .collect();
        for i in dirty {
            self.save(i, false, None, window, cx);
        }
    }

    /// The editor reported an edit (from `on_edits`): marks follow it, and a change in
    /// progress counts it.
    pub(super) fn vim_observed(
        &mut self,
        state: &Entity<EditorState>,
        before: &Rope,
        ev: &InputEditsEvent,
        cx: &App,
    ) {
        if self.vim.vim.is_none() || self.vim.buffer != Some(state.entity_id()) {
            return;
        }
        // The engine's own edit, its undo or redo (ADR 1291), or `None`: the IDE's.
        let by = match self.vim.expect.next() {
            Some(vim::events::Expected::Skip) => return,
            by => by,
        };
        let buffer = state.entity_id().as_u64();
        // An edit the adapter did not make: the editor's typing joins its undo step as
        // gpui-base joins it; the adapter's own were counted when made (ADR 1420).
        if by.is_none() {
            match ev.edits() {
                [(e, after)] => {
                    self.vim
                        .steps
                        .ide(e.start_byte, e.old_end_byte, e.new_end_byte, before, after)
                }
                edits => {
                    let changed = edits.last().is_some_and(|(_, after)| after != before);
                    self.vim.steps.ide_batch(edits.len(), changed);
                }
            }
        }
        // Where the editor's caret is after the edit: an input method typed there (ADR 1272).
        let caret = state.read(cx).cursor();
        if let Some(v) = self.vim.vim.as_mut() {
            let mut prev = before;
            for (e, after) in ev.edits() {
                // An input method's commit comes as one edit over the whole text (ADR 1229).
                let (s, oe, ne) = vim::narrow_edit(
                    prev,
                    after,
                    e.start_byte,
                    e.old_end_byte,
                    e.new_end_byte,
                    caret,
                );
                v.observed_edit(buffer, s, oe, ne, by, after);
                prev = after;
            }
        }
    }

    /// The line-ending check made the newest edit to `state` again converted, or undid and
    /// redid something else: the `events` that come of its undo and redo are passed over, and
    /// Vim takes the line breaks it fixed (`fixes`, each a `\r` added at that offset, or
    /// taken from it when not `added`, once the ones before it are fixed). Its undo and
    /// redo, taken as edits, moved an insert's start before the break `o` had just opened
    /// (hardening U, ADR 1222).
    pub(super) fn vim_line_endings_fixed(
        &mut self,
        state: &Entity<EditorState>,
        fixes: &[usize],
        added: bool,
        events: usize,
        cx: &mut Context<Self>,
    ) {
        if self.vim.vim.is_none() || self.vim.buffer != Some(state.entity_id()) {
            return;
        }
        self.vim.expect.skip(events);
        // Its undo took the newest step back and its redo or edit made one: as many steps,
        // the typing before closed (ADR 1420).
        self.vim.steps.boundary();
        self.vim_forget_unsent_events(cx);
        let buffer = state.entity_id().as_u64();
        if let Some(v) = self.vim.vim.as_mut() {
            for &at in fixes {
                v.observed_line_ending(buffer, at, added);
            }
        }
    }

    /// The active editor's caret moved (a click, a jump, an IDE action): the engine adopts
    /// it, or a mouse selection becomes visual mode. Between two slices of a run that is
    /// also the run's own IDE actions landing (deferred to the end of the update) and an IDE
    /// edit placing the caret: the next slice goes on from there. A click stopped the run
    /// already (hardening AB, ADR 1290).
    pub(super) fn vim_caret_moved(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        if self.vim.buffer != Some(state.entity_id()) {
            return;
        }
        // Go to Definition's answer landed in this editor (it moves the caret), or can no
        // longer land (gpui-base drops it once the caret or the text moved): a tab switch
        // from here on is not the command's (hardening AO, ADR 1422).
        let landed = match &self.vim.definition_at {
            Some((id, at, text)) if *id == state.entity_id() => {
                let s = state.read(cx);
                s.cursor() != *at || s.text() != text
            }
            _ => false,
        };
        if landed {
            self.vim_ctrl_o_wait_over();
        }
        let read_only = self.vim_read_only(state);
        let Some(vim) = self.vim.vim.as_mut() else {
            return;
        };
        if matches!(vim.mode(), Mode::Insert | Mode::Replace | Mode::Cmdline(_)) {
            return;
        }
        let (text, cursor, sel, reversed) = {
            let s = state.read(cx);
            (
                s.text().clone(),
                s.cursor(),
                s.selected_range(),
                s.is_selection_reversed(),
            )
        };
        let read_clip = || None;
        let paths = |_: &str| Vec::new();
        let ctx = Ctx {
            text: &text,
            cursor,
            view: View::default(),
            syntax: None,
            native_insert: true,
            clipboard: &read_clip,
            buffer: state.entity_id().as_u64(),
            dirty: false,
            elixir: false,
            heex: false,
            paths: &paths,
            read_only,
        };
        if !sel.is_empty() && vim.mode() == Mode::Normal && !vim.expects(cursor) {
            vim.mouse_select(&ctx, sel, reversed);
            self.vim_publish(cx);
            return;
        }
        let effects = vim.sync(&ctx);
        self.vim_sync_effects(state, effects, cx);
        self.vim_publish(cx);
        // A click or a scroll: the block cursor follows. Drawing it notifies the editor,
        // which calls this again; the key stops that.
        if self.vim_paint_key(state, cx) != self.vim.painted {
            self.vim_paint(state, cx);
        }
    }

    fn vim_paint_key(
        &self,
        state: &Entity<EditorState>,
        cx: &App,
    ) -> Option<(EntityId, usize, Mode, usize, usize)> {
        let vim = self.vim.vim.as_ref()?;
        let s = state.read(cx);
        let top = s.visible_row_range().map_or(0, |r| r.start);
        Some((
            state.entity_id(),
            s.cursor(),
            vim.mode(),
            s.text().len(),
            top,
        ))
    }

    /// After a key: the status, the block cursor, search matches and the mapping timeout.
    fn vim_after(
        &mut self,
        state: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.vim_publish(cx);
        self.vim_paint(state, cx);
        let Some(vim) = self.vim.vim.as_ref() else {
            return;
        };
        self.vim.timer = vim.needs_timeout().then(|| {
            let ms = vim.options.timeoutlen;
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
                this.update_in(cx, |this, window, cx| {
                    if let Some(v) = this.vim.vim.as_mut() {
                        v.timeout();
                    }
                    this.vim_run(window, cx);
                })
                .ok();
            })
        });
    }

    /// The status bar's view, when it changed.
    fn vim_publish(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.vim.vim.as_ref() {
            // While a run is sliced, platform text is keys queued after it (ADR 1273).
            let route = if self.vim.resume {
                TextRoute::Keys
            } else {
                route_for(v.mode())
            };
            self.vim.route.set(route);
        }
        let status = self.vim.vim.as_ref().map(|v| v.status());
        if status != self.vim.status {
            self.vim.status = status.clone();
            cx.emit(EditorsEvent::VimStatus(status));
            cx.notify();
        }
    }

    /// The status and the decorations again (Vim turned on, a tab switch).
    pub(super) fn vim_refresh(&mut self, cx: &mut Context<Self>) {
        if self.vim.vim.is_none() {
            return;
        }
        if let Some(ix) = self.active {
            let state = self.tabs[ix].state.clone();
            if self.vim.buffer != Some(state.entity_id()) {
                self.vim_switch(state.entity_id());
                self.vim_resume_after_switch(&state, cx);
            }
            self.vim_paint(&state, cx);
        }
        self.vim_publish(cx);
    }

    /// `<C-o>`'s command opened this tab (`:e`, `gd`): the insert goes on here now, so the
    /// badge, the caret and the keys typed next are insert mode's (hardening AL, ADR 1395).
    fn vim_resume_after_switch(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let read_only = self.vim_read_only(state);
        let Some(vim) = self.vim.vim.as_mut() else {
            return;
        };
        if !vim.resume_pending() {
            return;
        }
        let (text, cursor) = {
            let s = state.read(cx);
            (s.text().clone(), s.cursor())
        };
        let read_clip = || None;
        let paths = |_: &str| Vec::new();
        let ctx = Ctx {
            text: &text,
            cursor,
            view: View::default(),
            syntax: None,
            native_insert: true,
            clipboard: &read_clip,
            buffer: state.entity_id().as_u64(),
            dirty: false,
            elixir: false,
            heex: false,
            paths: &paths,
            read_only,
        };
        let effects = vim.sync(&ctx);
        self.vim_sync_effects(state, effects, cx);
    }

    /// The block cursor in normal mode, and the search matches near the visible lines.
    fn vim_paint(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let Some(vim) = self.vim.vim.as_ref() else {
            return;
        };
        let p = *crate::design::colors(cx);
        let (text, cursor, rows) = {
            let s = state.read(cx);
            (s.text().clone(), s.cursor(), s.visible_row_range())
        };
        let t = Text::new(&text);
        let block = matches!(vim.mode(), Mode::Normal | Mode::Visual(_) | Mode::Replace);
        let cursor_decos: Vec<RangeDecoration> = if block && cursor < text.len() {
            let c = if matches!(vim.mode(), Mode::Visual(_)) {
                vim.cursor().min(text.len())
            } else {
                cursor
            };
            let end = t.next(c).max(c + 1).min(text.len());
            vec![
                RangeDecoration::new(c..end)
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(p.accent.opacity(BLOCK_CURSOR_ALPHA)),
            ]
        } else {
            Vec::new()
        };
        let search_decos: Vec<RangeDecoration> = match &self.vim.highlight {
            Some(h) => {
                let (top, bottom) = rows.map_or((0, 60), |r| (r.start, r.end));
                let first = top.saturating_sub(HIGHLIGHT_MARGIN).min(t.last_line());
                let last = (bottom + HIGHLIGHT_MARGIN).min(t.last_line());
                let span = t.line_start(first)..t.line_end(last);
                let span = match &h.within {
                    Some(w) => span.start.max(w.start)..span.end.min(w.end),
                    None => span,
                };
                if span.start < span.end {
                    let hay = text.slice(span.clone()).to_string();
                    crate::vim::search::matches_in(&hay, &h.pattern, 0..hay.len(), HIGHLIGHT_CAP)
                        .into_iter()
                        .map(|m| {
                            RangeDecoration::new(span.start + m.start..span.start + m.end)
                                .with_style(RangeDecorationStyle::Fill)
                                .with_color(p.warning.opacity(MATCH_ALPHA))
                        })
                        .collect()
                } else {
                    Vec::new()
                }
            }
            None => Vec::new(),
        };
        set_decos(&mut self.vim.cursor_deco, state, cursor_decos, cx);
        set_decos(&mut self.vim.search_deco, state, search_decos, cx);
        self.vim.painted = self.vim_paint_key(state, cx);
    }

    fn clear_vim_decorations(&mut self, cx: &mut Context<Self>) {
        for slot in [&mut self.vim.cursor_deco, &mut self.vim.search_deco] {
            if let Some((_, c)) = slot.take() {
                c.set(Vec::new(), cx);
            }
        }
    }

    /// The command line strip under the editor (`:`, `/`, `?`), with `:` completions.
    pub(super) fn vim_cmdline(&self, cx: &App) -> Option<AnyElement> {
        use crate::design::{TypeScale as _, radius, space};
        let status = self.vim.status.as_ref()?;
        let (prompt, text) = status.cmdline.clone()?;
        let p = *crate::design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let completions = (!status.completions.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(space::S1)
                .px(space::S2)
                .pt(space::S1)
                .children(
                    status
                        .completions
                        .iter()
                        .take(40)
                        .enumerate()
                        .map(|(i, c)| {
                            let on = status.completion_ix == Some(i);
                            div()
                                .px(space::S1)
                                .rounded(radius::SM)
                                .when(on, |d| d.bg(p.selected).text_color(p.text))
                                .when(!on, |d| d.text_color(p.text_muted))
                                .child(SharedString::from(c.clone()))
                        }),
                )
        });
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .bg(p.chrome)
                .border_t_1()
                .border_color(p.border)
                .font_family(mono)
                .text_ui()
                .children(completions)
                .child(
                    div()
                        .h(crate::design::size::ROW)
                        .px(space::S2)
                        .flex()
                        .items_center()
                        .text_color(p.text)
                        .child(format!("{prompt}{text}"))
                        .child(
                            div()
                                .w(CARET_W)
                                .h(crate::design::size::ICON_BUTTON_SM)
                                .bg(p.accent),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// The command line's caret.
const CARET_W: Pixels = px(2.);

/// Applies the keymap's Vim lines over the default mappings; `actions` are the Iridis
/// action names a right-hand side may name. Returns the lines it skipped, with why.
pub fn apply_keymap(vim: &mut Vim, lines: &[String], actions: &[&str]) -> Vec<String> {
    use crate::vim::mapping::{self, Line};
    let mut maps = mapping::defaults(Key::ch(' '));
    let mut leader = Key::ch(' ');
    let mut errors = Vec::new();
    let is_action = |name: &str| actions.contains(&name);
    for line in lines {
        match mapping::parse_line(line, leader, &is_action) {
            Ok(Some(Line::Leader(k))) => {
                // The defaults follow the leader when it is set before any mapping.
                leader = k;
                let user: Vec<_> = maps_user(&maps);
                maps = mapping::defaults(k);
                for (mode, m) in user {
                    maps.add(mode, m);
                }
            }
            Ok(Some(Line::Map(modes, m))) => {
                for mode in modes {
                    maps.add(mode, m.clone());
                }
            }
            Ok(Some(Line::Unmap(modes, lhs))) => {
                for mode in modes {
                    maps.remove(mode, &lhs);
                }
            }
            Ok(Some(Line::Set(items))) => {
                for item in items.split_whitespace() {
                    if let Err(e) = vim.options.set(item) {
                        errors.push(format!("`{}`: {e}", line.trim()));
                    }
                }
            }
            Ok(None) => {}
            Err(e) => errors.push(format!("`{}`: {e}", line.trim())),
        }
    }
    vim.set_mappings(maps, leader);
    errors
}

fn maps_user(
    m: &crate::vim::mapping::Mappings,
) -> Vec<(crate::vim::mapping::MapMode, crate::vim::mapping::Mapping)> {
    use crate::vim::mapping::MapMode::*;
    [Normal, Visual, OpPending, Insert, Cmdline]
        .into_iter()
        .flat_map(|mode| {
            m.of(mode)
                .iter()
                .filter(|x| x.user)
                .map(move |x| (mode, x.clone()))
        })
        .collect()
}

fn set_decos(
    slot: &mut Option<(EntityId, RangeDecorationCollection)>,
    state: &Entity<EditorState>,
    decos: Vec<RangeDecoration>,
    cx: &mut Context<Editors>,
) {
    match slot {
        Some((id, c)) if *id == state.entity_id() => c.set(decos, cx),
        _ => {
            if let Some((_, old)) = slot.take() {
                old.set(Vec::new(), cx);
            }
            if decos.is_empty() {
                return;
            }
            let c = state.update(cx, |s, cx| s.create_range_decorations_collection(decos, cx));
            *slot = Some((state.entity_id(), c));
        }
    }
}

fn vim_scroll(state: &Entity<EditorState>, s: Scroll, cx: &mut Context<Editors>) {
    let (lh, rows, line) = {
        let st = state.read(cx);
        let line = Text::new(st.text()).line_of(st.cursor());
        (
            st.line_height().map(f32::from),
            st.visible_row_range(),
            line,
        )
    };
    let (Some(lh), Some(rows)) = (lh, rows) else {
        return;
    };
    let lines = match s {
        Scroll::Lines(n) => n as f64,
        Scroll::CursorTop => line as f64 - rows.start as f64,
        Scroll::CursorCenter => line as f64 - (rows.start + rows.end) as f64 / 2.0,
        Scroll::CursorBottom => line as f64 - rows.end.saturating_sub(1) as f64,
    };
    if lines != 0.0 {
        state.update(cx, |st, cx| st.scroll_by_y_f64(-lines * f64::from(lh), cx));
    }
}

/// A GPUI keystroke for a key the engine made up (a mapping's right-hand side).
fn keystroke_of(k: Key) -> Option<Keystroke> {
    let key = match k.code {
        Code::Char(' ') => "space".to_owned(),
        Code::Char(c) => c.to_lowercase().to_string(),
        Code::Esc => "escape".into(),
        Code::Enter => "enter".into(),
        Code::Tab => "tab".into(),
        Code::Backspace => "backspace".into(),
        Code::Delete => "delete".into(),
        Code::Up => "up".into(),
        Code::Down => "down".into(),
        Code::Left => "left".into(),
        Code::Right => "right".into(),
        Code::Home => "home".into(),
        Code::End => "end".into(),
        Code::PageUp => "pageup".into(),
        Code::PageDown => "pagedown".into(),
        Code::Insert => "insert".into(),
        Code::F(n) => format!("f{n}"),
    };
    let key_char = match k.code {
        Code::Char(c) if !k.ctrl && !k.cmd => Some(c.to_string()),
        _ => None,
    };
    let shift = k.shift || matches!(k.code, Code::Char(c) if c.is_uppercase());
    Some(Keystroke {
        modifiers: Modifiers {
            control: k.ctrl,
            alt: k.alt,
            shift,
            platform: k.cmd,
            function: false,
        },
        key,
        key_char,
    })
}

/// Files for `:e` completion: the entries of the directory typed so far (relative to the
/// project), directories with a trailing `/`.
fn complete_paths(root: Option<&Path>, typed: &str) -> Vec<String> {
    let (dir, prefix) = match typed.rfind('/') {
        Some(i) => (&typed[..=i], &typed[i + 1..]),
        None => ("", typed),
    };
    let base = match root {
        Some(r) if !Path::new(dir).is_absolute() => r.join(dir),
        _ => Path::new(if dir.is_empty() { "." } else { dir }).to_path_buf(),
    };
    let Ok(rd) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
                return None;
            }
            let slash = if e.file_type().ok()?.is_dir() {
                "/"
            } else {
                ""
            };
            Some(format!("{dir}{name}{slash}"))
        })
        .take(200)
        .collect();
    out.sort();
    out
}

/// Vim mode's rows in Keys for This View (ADR 0700's hook, ADR 0685): the essentials, then
/// the keys that run IDE actions (the defaults and the user's keymap lines), while Vim mode
/// is on and an editor has focus.
pub struct VimKeysProvider;

/// The essentials, in Vim notation.
const ESSENTIALS: &[(&str, &str)] = &[
    ("i a o O", "Insert before, after, below, above"),
    ("Esc", "Back to normal mode"),
    ("v V Ctrl-v", "Visual: characters, lines, block"),
    ("h j k l  w b e  0 ^ $", "Move: characters, words, line"),
    (
        "gg G  { }  %",
        "File start and end, paragraphs, matching pair",
    ),
    ("f t F T ; ,", "Find a character on the line"),
    (
        "d c y  > < =",
        "Delete, change, yank, indent, reindent (+ motion)",
    ),
    (
        "p P  x  r  J  ~",
        "Put, delete a character, replace, join, toggle case",
    ),
    ("u  Ctrl-r  .", "Undo, redo, repeat the last change"),
    (
        "iw aw  i( a\"  it at",
        "Text objects: word, brackets, quotes, tags",
    ),
    ("ie ae", "Elixir: inside or around the do … end block"),
    (
        "/ ? n N * #",
        "Search forward, backward, next, previous, word",
    ),
    (
        "\"a  q a  @a  m a  'a",
        "Register, macro record and play, mark",
    ),
    (
        ":w  :q  :e file  :%s/a/b/g",
        "Save, close, open, substitute",
    ),
];

impl crate::learn_ui::keys::KeysProvider for VimKeysProvider {
    fn sections(
        &self,
        contexts: &[KeyContext],
        cx: &App,
    ) -> Vec<crate::learn_ui::keys::KeySection> {
        use crate::learn_ui::keys::{KeyRow, KeySection};
        let on = cx.try_global::<VimSetting>().is_some_and(|v| v.0);
        let in_editor = contexts
            .iter()
            .any(|c| c.contains("Input") && c.get("mode").is_some_and(|m| m == "editor"));
        if !on || !in_editor {
            return Vec::new();
        }
        let essentials = ESSENTIALS
            .iter()
            .map(|(k, l)| KeyRow {
                keys: SharedString::new_static(k),
                label: SharedString::new_static(l),
            })
            .collect();
        // The IDE keys from the mappings Vim mode uses now.
        let mut vim = Vim::new();
        let lines = cx
            .try_global::<VimKeymap>()
            .map(|k| k.0.clone())
            .unwrap_or_default();
        let actions: Vec<&str> = cx
            .all_action_names()
            .iter()
            .map(|n| n.strip_prefix("iridis::").unwrap_or(n))
            .collect();
        apply_keymap(&mut vim, &lines, &actions);
        let leader = vim.leader();
        let mut ide: Vec<KeyRow> = vim
            .mappings()
            .of(vim::mapping::MapMode::Normal)
            .iter()
            .filter_map(|m| {
                let vim::mapping::Rhs::Action(a) = &m.rhs else {
                    return None;
                };
                let keys: Vec<String> = m
                    .lhs
                    .iter()
                    .map(|k| {
                        if *k == leader {
                            "Space".to_owned()
                        } else {
                            k.to_string()
                        }
                    })
                    .collect();
                Some(KeyRow {
                    keys: keys.join(" ").into(),
                    label: action_label(a).into(),
                })
            })
            .collect();
        ide.sort_by(|a, b| a.keys.cmp(&b.keys));
        vec![
            KeySection {
                title: "Vim: Normal mode".into(),
                note: Some(
                    "Counts go first (3w, 2dd). Toggle Vim Mode in the palette turns it off."
                        .into(),
                ),
                rows: essentials,
            },
            KeySection {
                title: "Vim: IDE keys".into(),
                note: Some(
                    "Space is the leader. Add your own in keymap.txt (nmap <leader>x Action)."
                        .into(),
                ),
                rows: ide,
            },
        ]
    }
}

/// The palette's name for an action (`GoToDefinition` → "Go to Definition").
fn action_label(name: &str) -> String {
    let full = if name.contains("::") {
        name.to_owned()
    } else {
        format!("iridis::{name}")
    };
    crate::actions::COMMANDS
        .iter()
        .find(|c| (c.action)().name() == full)
        .map(|c| c.name.to_owned())
        .unwrap_or_else(|| name.rsplit("::").next().unwrap_or(name).to_owned())
}

/// Registers [`VimKeysProvider`] once per app.
pub fn register_keys_provider(cx: &mut App) {
    struct Registered;
    impl Global for Registered {}
    if cx.has_global::<Registered>() {
        return;
    }
    cx.set_global(Registered);
    crate::learn_ui::keys::register(cx, std::rc::Rc::new(VimKeysProvider));
}

/// Where the caret goes after an undo or redo that left `selected` (the restored text)
/// selected: its start. `None` when nothing is selected (the caret stays).
fn history_caret(selected: std::ops::Range<usize>) -> Option<usize> {
    (!selected.is_empty()).then_some(selected.start)
}

#[cfg(test)]
mod tests {
    use super::history_caret;

    #[test]
    fn undo_selection_collapses_to_the_change_start() {
        // `dd` then `u`: the line comes back selected; normal mode wants a caret at its start.
        assert_eq!(history_caret(40..72), Some(40));
        assert_eq!(history_caret(40..40), None);
    }
}
