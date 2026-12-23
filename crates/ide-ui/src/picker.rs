//! One picker overlay for quick-open (Ctrl+P), the command palette (Ctrl+Shift+P) and
//! go-to-symbol (Ctrl+Shift+O / Ctrl+T).
//!
//! Items are built off the UI thread per project snapshot (files) or per workspace index
//! build (symbols; from the outline when first needed until the index exists), with an `ide_search::Candidates` set beside them (candidate index = item
//! index). Each keystroke runs `QuickOpen::update` (B-04: fzf-v2-style ranking, narrowing on
//! typing, kept levels on backspace) or, for commands, `CommandPalette::update` (titles and
//! aliases); both reuse their buffers, so a keystroke allocates nothing in the matcher
//! (`ListMatcher`, tested with `assert_allocs!`). Only visible rows are rendered and
//! highlighted. ADR 0194.

use crate::design::{TypeScale as _, radius, size, space};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::base::input::{Escape, MoveDown, MoveUp};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_search::{Candidates, CommandPalette, PaletteMatch, QuickOpen};

use crate::actions::{PICKER, picker as pa};

/// What a picker row does when chosen.
#[derive(Clone, Debug)]
pub enum Payload {
    /// Open a file.
    File(PathBuf),
    /// Run `COMMANDS[i]`.
    Command(usize),
    /// Open a file at a 0-based line (the path shared by the file's rows).
    Symbol(Arc<Path>, u32),
    /// Evaluate Selection's target (C-20): 0 automatic, then the targets in order.
    EvalTarget(u8),
    /// A branch, Create Branch… or a commit of the log (C-09b).
    Git(crate::git_ui::GitPick),
    /// Ctrl+.'s quick fix `i` (O-02), kept by the workspace.
    QuickFix(usize),
}

/// One row.
pub struct PickerItem {
    /// Byte offset of `label` inside the candidate text (for highlighting).
    pub label_start: u32,
    /// Main text.
    pub label: SharedString,
    /// Secondary text (path, location), dimmed.
    pub detail: SharedString,
    /// Right-aligned text (shortcut).
    pub right: SharedString,
    /// Small colored badge before the label (`M`, `f`, …).
    pub badge: &'static str,
    /// Action.
    pub payload: Payload,
    /// Shown but not runnable, with the reason (e.g. "Trust this folder to run project
    /// code": ADR 0135, C-05 step 6).
    pub disabled: Option<SharedString>,
}

/// What a picker matches over.
pub enum PickerSource {
    /// Quick-open style: files or symbols, with their candidate set.
    Quick(Arc<[PickerItem]>, Arc<Candidates>),
    /// Commands: titles and aliases (`aliases` per item: the command's alias words).
    Palette(Arc<[PickerItem]>, Vec<&'static str>),
}

/// One result row: the item and, for commands matched through an alias, which one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    /// Item (= candidate / command) index.
    pub index: u32,
    /// The alias that matched (palette only).
    pub alias: Option<u32>,
}

/// The matching half of the picker, without UI: every keystroke goes through
/// [`update`](Self::update), highlights through [`positions`](Self::positions). Both reuse
/// their buffers (no allocation per keystroke after warm-up).
pub struct ListMatcher {
    kind: MatcherKind,
    hits: Vec<Hit>,
    total: usize,
}

// One matcher lives per open picker, so the size gap between variants costs
// nothing; boxing would add a pointer hop on every keystroke.
#[allow(clippy::large_enum_variant)]
enum MatcherKind {
    Quick(Arc<Candidates>, QuickOpen),
    Palette(CommandPalette),
}

impl ListMatcher {
    /// Over a candidate set.
    pub fn quick(cands: Arc<Candidates>) -> Self {
        ListMatcher {
            kind: MatcherKind::Quick(cands, QuickOpen::new(LIMIT)),
            hits: Vec::with_capacity(LIMIT),
            total: 0,
        }
    }

    /// Over commands: `titles[i]` with the space-separated words of `aliases[i]`.
    pub fn palette<'a>(titles: impl Iterator<Item = &'a str>, aliases: &[&str]) -> Self {
        let mut p = CommandPalette::new();
        for (i, t) in titles.enumerate() {
            let words: Vec<&str> = aliases
                .get(i)
                .map(|a| a.split_whitespace().collect())
                .unwrap_or_default();
            p.add(t, &words);
        }
        ListMatcher {
            kind: MatcherKind::Palette(p),
            hits: Vec::with_capacity(LIMIT),
            total: 0,
        }
    }

    /// Runs `query`; the results are [`hits`](Self::hits), best first.
    pub fn update(&mut self, query: &str) {
        self.hits.clear();
        match &mut self.kind {
            MatcherKind::Quick(cands, quick) => {
                let r = quick.update(cands, query);
                self.hits.extend(r.iter().map(|m| Hit {
                    index: m.index,
                    alias: None,
                }));
                self.total = quick.total_matches();
            }
            MatcherKind::Palette(p) => {
                let r = p.update(query, LIMIT);
                self.hits.extend(r.iter().map(|m| Hit {
                    index: m.command,
                    alias: m.alias,
                }));
                self.total = r.len();
            }
        }
    }

    /// The current results.
    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    /// How many candidates match (more than [`hits`](Self::hits) when over the limit).
    pub fn total_matches(&self) -> usize {
        self.total
    }

    /// Matched byte offsets of `hit` in its candidate text (the path, symbol label or
    /// command title; empty for an alias match).
    pub fn positions(&mut self, hit: Hit, out: &mut Vec<u32>) {
        out.clear();
        match &mut self.kind {
            MatcherKind::Quick(cands, quick) => {
                quick.positions(cands, hit.index, out);
            }
            MatcherKind::Palette(p) => {
                if hit.alias.is_none() {
                    let m = PaletteMatch {
                        command: hit.index,
                        score: 0,
                        alias: None,
                    };
                    p.positions(&m, out);
                }
            }
        }
    }

    /// For an alias match: the alias, to show as a hint ("Open IEx — repl").
    pub fn hint(&self, hit: Hit) -> Option<&str> {
        let MatcherKind::Palette(p) = &self.kind else {
            return None;
        };
        hit.alias?;
        Some(p.matched_text(&PaletteMatch {
            command: hit.index,
            score: 0,
            alias: hit.alias,
        }))
    }
}

/// Which list the picker shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerMode {
    /// Project files.
    Files,
    /// App commands.
    Commands,
    /// Modules and functions.
    Symbols,
    /// The refactorings at the editor's cursor (C-19, Ctrl/Cmd+.).
    Refactor,
    /// Where Evaluate Selection runs (C-20).
    EvalTarget,
    /// Git: Switch Branch… (C-09b).
    Branches,
    /// Git: Log and File History (C-09b).
    GitLog,
}

/// Emitted to the workspace.
pub enum PickerEvent {
    /// A row was chosen.
    Confirm(Payload),
    /// Closed without choosing.
    Dismiss,
    /// A disabled row was chosen: say why.
    Disabled(SharedString),
}

const LIMIT: usize = 200;
const ROW_H: f32 = 30.;

/// The picker overlay.
pub struct Picker {
    mode: PickerMode,
    items: Arc<[PickerItem]>,
    input: Entity<InputState>,
    matcher: ListMatcher,
    selected: usize,
    scroll: UniformListScrollHandle,
    positions: Vec<u32>,
    _sub: Subscription,
}

impl EventEmitter<PickerEvent> for Picker {}

impl Picker {
    /// A picker over `items`, focused.
    pub fn new(
        mode: PickerMode,
        source: PickerSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (items, matcher) = match source {
            PickerSource::Quick(items, cands) => (items, ListMatcher::quick(cands)),
            PickerSource::Palette(items, aliases) => {
                let m = ListMatcher::palette(items.iter().map(|i| i.label.as_ref()), &aliases);
                (items, m)
            }
        };
        let placeholder = match mode {
            PickerMode::Files => "Go to file…",
            PickerMode::Commands => "Type a command…",
            PickerMode::Symbols => "Go to module or function…  (e.g. acc dep)",
            PickerMode::Refactor => "Quick fixes and refactorings…",
            PickerMode::EvalTarget => "Evaluate Selection runs in…",
            PickerMode::Branches => "Switch to branch…",
            PickerMode::GitLog => "Show commit…",
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let q = input.read(cx).value();
                    this.set_query(&q, cx);
                }
                InputEvent::PressEnter { .. } => this.confirm(window, cx),
                _ => {}
            },
        );
        input.update(cx, |s, cx| s.focus(window, cx));
        let mut this = Self {
            mode,
            items,
            input,
            matcher,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            positions: Vec::new(),
            _sub: sub,
        };
        this.set_query("", cx);
        this
    }

    /// Current mode.
    pub fn mode(&self) -> PickerMode {
        self.mode
    }

    fn set_query(&mut self, q: &str, cx: &mut Context<Self>) {
        self.matcher.update(q);
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn move_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.matcher.hits().len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, n as isize - 1) as usize;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn confirm(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = self.matcher.hits().get(self.selected) {
            let item = &self.items[m.index as usize];
            match &item.disabled {
                Some(why) => cx.emit(PickerEvent::Disabled(why.clone())),
                None => cx.emit(PickerEvent::Confirm(item.payload.clone())),
            }
        }
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, muted, sel_bg, hl) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_active,
            theme.primary,
        );
        let (c_mod, c_fn, c_priv, c_macro) = (
            theme.cyan,
            theme.blue,
            theme.muted_foreground,
            theme.magenta,
        );
        let items = self.items.clone();
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(&m) = self.matcher.hits().get(ix) else {
                break;
            };
            let item = &items[m.index as usize];
            let selected = ix == self.selected;
            let hint = self
                .matcher
                .hint(m)
                .map(|a| SharedString::from(format!("— {a}")));
            // Highlight matched characters that fall inside the label.
            self.matcher.positions(m, &mut self.positions);
            let start = item.label_start as usize;
            let label_len = item.label.len();
            let label: &str = &item.label;
            let highlights: Vec<_> = self
                .positions
                .iter()
                .filter_map(|&p| {
                    let p = (p as usize).checked_sub(start)?;
                    if p >= label_len || !label.is_char_boundary(p) {
                        return None;
                    }
                    let end = (p + 1..=label_len).find(|&e| label.is_char_boundary(e))?;
                    Some((
                        p..end,
                        HighlightStyle {
                            color: Some(hl),
                            font_weight: Some(FontWeight::BOLD),
                            ..Default::default()
                        },
                    ))
                })
                .collect();
            let badge_color = match item.badge {
                "M" => c_mod,
                "p" => c_priv,
                "m" | "g" => c_macro,
                _ => c_fn,
            };
            out.push(
                div()
                    .id(("pk", ix))
                    .h(px(ROW_H))
                    .w_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_ui()
                    .text_color(fg)
                    .rounded(radius::MD)
                    .when(selected, |d| d.bg(sel_bg))
                    .when(!item.badge.is_empty(), |d| {
                        d.child(
                            div()
                                .w(px(14.))
                                .flex_none()
                                .text_small()
                                .font_weight(FontWeight::BOLD)
                                .text_color(badge_color)
                                .child(item.badge),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .child(StyledText::new(item.label.clone()).with_highlights(highlights)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_small()
                            .text_color(muted)
                            .child(item.detail.clone()),
                    )
                    .when_some(hint, |d, h| {
                        d.child(div().flex_none().text_small().text_color(muted).child(h))
                    })
                    .when_some(item.disabled.clone(), |d, why| {
                        d.text_color(muted).child(
                            div()
                                .flex_none()
                                .text_small()
                                .text_color(muted)
                                .italic()
                                .child(why),
                        )
                    })
                    .when(!item.right.is_empty(), |d| {
                        d.child(crate::design::ui::kbd(item.right.clone(), cx))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.selected = ix;
                        this.confirm(window, cx);
                    }))
                    .into_any_element(),
            );
        }
        out
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (popover, border, muted) = (theme.popover, theme.border, theme.muted_foreground);
        let count = self.matcher.hits().len();
        let matching = self.matcher.total_matches();
        let list_h = (count.min(14) as f32 * ROW_H + 8.).max(40.);
        let total = self.items.len();
        div()
            .id("picker-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Dismiss)),
            )
            .child(
                div()
                    .id("picker")
                    .key_context(PICKER)
                    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                        cx.stop_propagation();
                        this.move_by(-1, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                        cx.stop_propagation();
                        this.move_by(1, cx);
                    }))
                    .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                        cx.stop_propagation();
                        cx.emit(PickerEvent::Dismiss);
                    }))
                    .on_action(cx.listener(|this, _: &pa::SelectPrev, _, cx| this.move_by(-1, cx)))
                    .on_action(cx.listener(|this, _: &pa::SelectNext, _, cx| this.move_by(1, cx)))
                    .on_action(cx.listener(|this, _: &pa::PageUp, _, cx| this.move_by(-10, cx)))
                    .on_action(cx.listener(|this, _: &pa::PageDown, _, cx| this.move_by(10, cx)))
                    .on_action(
                        cx.listener(|this, _: &pa::Confirm, window, cx| this.confirm(window, cx)),
                    )
                    .on_action(
                        cx.listener(|_, _: &pa::Dismiss, _, cx| cx.emit(PickerEvent::Dismiss)),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .mt(size::PALETTE_TOP)
                    .w(size::PALETTE_WIDTH)
                    .max_w_full()
                    .h_auto()
                    .flex()
                    .flex_col()
                    .bg(popover)
                    .border_1()
                    .border_color(border)
                    .rounded(radius::LG)
                    .shadow_lg()
                    .overflow_hidden()
                    .child(
                        // A borderless field, as in IntelliJ's Search Everywhere and
                        // Xcode's Open Quickly: the popover is the field's frame.
                        div()
                            .px(space::S2)
                            .py(space::S1_5)
                            .border_b_1()
                            .border_color(border)
                            .child(
                                Input::new(&self.input)
                                    .appearance(false)
                                    .prefix(Icon::new(IconName::Search).small().text_color(muted)),
                            ),
                    )
                    .child(if count == 0 {
                        div()
                            .p_3()
                            .text_ui()
                            .text_color(muted)
                            .child("No matches")
                            .into_any_element()
                    } else {
                        div()
                            .relative()
                            .h(px(list_h))
                            .child(
                                uniform_list("picker-rows", count, cx.processor(Self::render_rows))
                                    .size_full()
                                    .p_1()
                                    .track_scroll(&self.scroll),
                            )
                            .vertical_scrollbar(&self.scroll)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .border_t_1()
                            .border_color(border)
                            .text_small()
                            .text_color(muted)
                            .flex()
                            .child(match self.mode {
                                PickerMode::Files => "files",
                                PickerMode::Commands => "commands",
                                PickerMode::Symbols => "symbols · syntactic",
                                PickerMode::Refactor => {
                                    "quick fixes, then refactorings at the cursor"
                                }
                                PickerMode::EvalTarget => "evaluation targets",
                                PickerMode::Branches => "branches",
                                PickerMode::GitLog => "commits",
                            })
                            .child(div().ml_auto().child(if matching > count {
                                format!("top {count} of {matching} matches · {total}")
                            } else {
                                format!("{count} of {total}")
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ide_perf::assert_allocs;
    use ide_search::{CandidateKind, Candidates};

    use super::ListMatcher;

    /// 50k candidates like a large project's files and symbols.
    fn set_50k() -> Candidates {
        let mut c = Candidates::new();
        let dirs = [
            "lib/accounts",
            "lib/billing/invoices",
            "test/support",
            "lib/web/live",
        ];
        for i in 0..20_000u32 {
            c.push_with(CandidateKind::Path, |s| {
                s.push_str(dirs[(i % 4) as usize]);
                s.push_str("/module_");
                s.push_str(&i.to_string());
                s.push_str(if i % 3 == 0 { "_test.exs" } else { ".ex" });
            });
        }
        for i in 0..30_000u32 {
            c.push_with(CandidateKind::Symbol, |s| {
                s.push_str("App.Accounts.Ledger");
                s.push_str(&(i % 97).to_string());
                s.push_str(".deposit_");
                s.push_str(&i.to_string());
                s.push_str("/2");
            });
        }
        c
    }

    /// B-04 acceptance in the GUI: after one warm-up pass, typing (and backspacing) in
    /// quick-open and the command palette allocates nothing in the matcher, highlights for
    /// the visible rows included.
    #[test]
    fn keystrokes_allocate_nothing_after_warmup() {
        let mut m = ListMatcher::quick(Arc::new(set_50k()));
        let mut pos = Vec::with_capacity(64);
        let typing = [
            "a", "ac", "acc", "acco", "accou", "accoun", "accou", "acc", "led", "ledg",
        ];
        let pass = |m: &mut ListMatcher, pos: &mut Vec<u32>| {
            for q in typing {
                m.update(q);
                for i in 0..m.hits().len().min(20) {
                    let h = m.hits()[i];
                    m.positions(h, pos);
                }
            }
        };
        pass(&mut m, &mut pos);
        assert!(m.total_matches() > 0);
        for q in typing {
            assert_allocs!(0, || m.update(q));
            for i in 0..m.hits().len().min(20) {
                let h = m.hits()[i];
                assert_allocs!(0, || m.positions(h, &mut pos));
            }
        }

        let titles = [
            "Open IEx",
            "Go to File…",
            "Toggle Theme",
            "Trust This Folder",
        ];
        let aliases = [
            "repl console iex shell",
            "quick open",
            "dark light",
            "security",
        ];
        let mut p = ListMatcher::palette(titles.into_iter(), &aliases);
        p.update("repl");
        assert_eq!(p.hits()[0].index, 0, "repl finds Open IEx");
        assert_eq!(p.hint(p.hits()[0]), Some("repl"));
        p.update("console");
        assert_eq!(p.hits()[0].index, 0);
        for q in ["r", "re", "rep", "repl", "t", "tr", "tru"] {
            p.update(q);
        }
        for q in ["r", "re", "rep", "repl", "t", "tr", "tru"] {
            assert_allocs!(0, || p.update(q));
        }
    }

    /// Keystroke time over 50k candidates (matcher plus highlights for 20 visible rows).
    /// Timing only means something in a release build:
    /// `cargo test -p ide-ui --release -- --ignored --nocapture quick_open_keystroke_time`.
    #[test]
    #[ignore = "timing; run in release"]
    fn quick_open_keystroke_time_on_50k() {
        let mut m = ListMatcher::quick(Arc::new(set_50k()));
        let mut pos = Vec::with_capacity(64);
        let typing = [
            "a",
            "ac",
            "acc",
            "acco",
            "accou",
            "accoun",
            "account",
            "accoun",
            "accou",
            "acco",
            "l",
            "le",
            "led",
            "ledg",
            "ledge",
            "ledger",
            "d",
            "de",
            "dep",
            "depo",
            "m",
            "mo",
            "mod",
            "modu",
            "modul",
            "module",
            "module_1",
            "module_12",
            "test",
            "tst",
        ];
        let mut times = Vec::new();
        for round in 0..20 {
            for q in typing {
                let t = std::time::Instant::now();
                m.update(q);
                for i in 0..m.hits().len().min(20) {
                    let h = m.hits()[i];
                    m.positions(h, &mut pos);
                }
                if round > 0 {
                    times.push(t.elapsed().as_secs_f64() * 1e3);
                }
            }
        }
        times.sort_by(f64::total_cmp);
        let p = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
        println!(
            "quick-open 50k keystroke: p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms (n={})",
            p(0.5),
            p(0.95),
            p(1.0),
            times.len()
        );
        assert!(p(0.95) <= 16.0);
    }
}
