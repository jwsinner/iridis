//! The suspect card (O-02; ADR 0862): over the editor, which shows the suspect line, a
//! card says what failed, where and how sure Iridis is (certain or likely, with why), the
//! clause comparison of a `FunctionClauseError` (the failing argument or guard marked in
//! each head) or a match's value against its pattern, then the fixes, then N-01's
//! explanation.
//!
//! Keyboard: Up/Down choose a fix, Enter takes it (an edit opens its preview; nothing is
//! applied from here), Escape closes. The card holds no project state: the workspace
//! gives it a [`Shown`] and acts on its events.

use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::component::{ActiveTheme as _, Icon, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::explain::Explanation;
use ide_suspect::clause::{ClauseReport, Part};
use ide_suspect::{Confidence, Label};

use super::{Offer, OfferAction};
use crate::design::ui::Tone;
use crate::design::{self, Palette, TypeScale as _, icon, radius, space, ui};

type Lucide = gpui_kit::assets::IconName;

/// The card's width and its tallest.
const CARD_W: Pixels = px(540.);
const CARD_MAX_H: Pixels = px(560.);
/// The line-number column of the clause comparison.
const LINE_COL_W: Pixels = px(44.);

actions!(suspect_card, [CardNext, CardPrev, CardChoose, CardClose]);

/// The card's key context.
pub const CONTEXT: &str = "SuspectCard";

/// Up/Down choose a fix, Enter takes it, Escape closes.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("down", CardNext, Some(CONTEXT)),
        KeyBinding::new("up", CardPrev, Some(CONTEXT)),
        KeyBinding::new("enter", CardChoose, Some(CONTEXT)),
        KeyBinding::new("escape", CardClose, Some(CONTEXT)),
    ]);
}

/// Where the suspect is.
#[derive(Clone, Debug)]
pub struct Where {
    /// The file.
    pub path: PathBuf,
    /// `lib/shop/cart.ex:42`.
    pub text: SharedString,
    /// 1-based line.
    pub line: u32,
    /// How sure, and why.
    pub label: Label,
    /// What is there ("the call to `Shop.Cart.add/2`").
    pub what: SharedString,
}

/// What the card shows.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    /// What failed (`FunctionClauseError`, `Recompile failed`, the compiler's word).
    pub title: SharedString,
    /// The message's first lines.
    pub message: SharedString,
    /// The suspect line.
    pub at: Option<Where>,
    /// The clause comparison.
    pub clauses: Option<ClauseReport>,
    /// Where the comparison stands ("Asking the running app…", why it can't).
    pub clause_note: Option<SharedString>,
    /// A match's pattern and value.
    pub mismatch: Option<(String, String)>,
    /// Facts.
    pub notes: Vec<String>,
    /// The fixes, best first.
    pub offers: Vec<Offer>,
    /// N-01's explanation.
    pub explanation: Option<Explanation>,
}

impl Shown {
    /// What the card may show (ADR 1000): every runtime value masked by the rule the
    /// debugger and O-01 use ([`ide_output::mask`]): the message and title, the clause
    /// comparison's arguments ([`ClauseReport::masked`]), the value against its pattern, the
    /// notes and the explanation. The suspect line, the heads and the fixes are the
    /// project's own text. Masking twice changes nothing.
    pub fn masked(mut self) -> Shown {
        use ide_output::mask::{mask_explanation, mask_text};
        let m = |s: &str| mask_text(s).into_owned();
        self.title = m(&self.title).into();
        self.message = m(&self.message).into();
        self.clauses = self.clauses.as_ref().map(ClauseReport::masked);
        self.mismatch = self.mismatch.map(|(p, v)| (m(&p), m(&v)));
        for n in &mut self.notes {
            *n = m(n);
        }
        self.explanation = self.explanation.map(mask_explanation);
        self
    }
}

/// What the card asks the workspace for.
pub enum CardEvent {
    /// Closed.
    Close,
    /// Open this file at this 1-based line.
    Open(PathBuf, u32),
    /// Take offer `i`.
    Choose(usize),
}

/// See the module docs.
pub struct SuspectCard {
    shown: Shown,
    selected: usize,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl EventEmitter<CardEvent> for SuspectCard {}

impl Focusable for SuspectCard {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SuspectCard {
    /// A card for `shown` (masked: [`Shown::masked`]).
    pub fn new(shown: Shown, cx: &mut Context<Self>) -> Self {
        let shown = shown.masked();
        Self {
            selected: first_enabled(&shown.offers),
            shown,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    /// What it shows.
    pub fn shown(&self) -> &Shown {
        &self.shown
    }

    /// Replaces what it shows (the helper's clause comparison arrived), keeping the choice
    /// when the offers are the same.
    pub fn set(&mut self, shown: Shown, cx: &mut Context<Self>) {
        let shown = shown.masked();
        if shown.offers.len() != self.shown.offers.len() {
            self.selected = first_enabled(&shown.offers);
        }
        self.shown = shown;
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.shown.offers.len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected as isize + by).rem_euclid(n as isize) as usize;
        cx.notify();
    }
}

fn first_enabled(offers: &[Offer]) -> usize {
    offers
        .iter()
        .position(|o| o.disabled.is_none())
        .unwrap_or(0)
}

/// The confidence chip: `certain` (success) or `likely` (warning).
fn confidence_badge(l: &Label, cx: &App) -> Div {
    let tone = match l.confidence {
        Confidence::Certain => Tone::Success,
        Confidence::Likely => Tone::Warning,
    };
    ui::badge(l.confidence.word(), Some(tone), cx)
}

/// `text` with the marked ranges on the danger tint.
fn marked(text: &str, marks: &[Range<usize>], p: &Palette) -> StyledText {
    let hl: Vec<(Range<usize>, HighlightStyle)> = marks
        .iter()
        .filter(|r| {
            r.end <= text.len() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end)
        })
        .map(|r| {
            (
                r.clone(),
                HighlightStyle {
                    background_color: Some(p.danger_tint),
                    color: Some(p.danger),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            )
        })
        .collect();
    StyledText::new(SharedString::from(text.to_owned())).with_highlights(hl)
}

/// Code spans of `text` (Markdown backticks) on the chip colour.
/// `text` with a capital first letter (unless it starts with code).
fn sentence(text: &str) -> String {
    let mut c = text.chars();
    match c.next() {
        Some(f) if f.is_lowercase() => f.to_uppercase().chain(c).collect(),
        _ => text.to_owned(),
    }
}

/// `text` with its Markdown code spans shown as code (chip background).
pub fn code_text(text: &str, p: &Palette) -> StyledText {
    with_code(text, p)
}

fn with_code(text: &str, p: &Palette) -> StyledText {
    let (plain, spans) = crate::learn_ui::explain::code_spans(text);
    let hl: Vec<(Range<usize>, HighlightStyle)> = spans
        .into_iter()
        .map(|r| {
            (
                r,
                HighlightStyle {
                    background_color: Some(p.chip),
                    ..Default::default()
                },
            )
        })
        .collect();
    StyledText::new(SharedString::from(plain)).with_highlights(hl)
}

impl SuspectCard {
    fn header(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        div()
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S3)
            .py(space::S2)
            .border_b_1()
            .border_color(p.border)
            .child(
                Icon::new(Lucide::Crosshair)
                    .size(icon::MD)
                    .flex_none()
                    .text_color(p.danger),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_ui()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text)
                    .child(self.shown.title.clone()),
            )
            .child(ui::spacer())
            .child(
                ui::icon_button("suspect-close", IconName::Close, "Close (Esc)", cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CardEvent::Close))),
            )
    }

    fn location(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = *design::colors(cx);
        let w = self.shown.at.clone()?;
        let (path, line) = (w.path.clone(), w.line);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(space::S1)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S1_5)
                        .child(
                            div()
                                .id("suspect-at")
                                .text_ui()
                                .text_color(p.link)
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .child(w.text.clone())
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(CardEvent::Open(path.clone(), line))
                                })),
                        )
                        .child(confidence_badge(&w.label, cx)),
                )
                .when(!w.what.is_empty(), |d| {
                    d.child(
                        div()
                            .text_ui()
                            .text_color(p.text)
                            .child(with_code(&sentence(&w.what), &p)),
                    )
                })
                .child(div().text_small().text_color(p.text_muted).child(with_code(
                    &format!("Why {}: {}", w.label.confidence.word(), w.label.why),
                    &p,
                ))),
        )
    }

    fn clauses(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let r = self.shown.clauses.as_ref();
        if r.is_none() && self.shown.clause_note.is_none() {
            return None;
        }
        let mut col = div().flex().flex_col().gap(space::S1);
        let title = match r {
            Some(r) => format!("Clauses of {} against the arguments", r.function),
            None => "Clauses against the arguments".to_owned(),
        };
        col = col.child(ui::section_label(title, cx));
        if let Some(r) = r {
            let label = r.label();
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .child(confidence_badge(&label, cx))
                    .child(
                        div()
                            .min_w_0()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(label.why.clone()),
                    ),
            );
            let mut args = div()
                .flex()
                .flex_col()
                .px(space::S2)
                .py(space::S1)
                .rounded(radius::SM)
                .bg(p.inset)
                .font_family(mono.clone())
                .text_small();
            for (i, a) in r.args.iter().enumerate() {
                args = args.child(
                    div()
                        .flex()
                        .gap(space::S2)
                        .child(
                            div()
                                .flex_none()
                                .text_color(p.text_subtle)
                                .child(format!("# {}", i + 1)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text)
                                .child(a.clone()),
                        ),
                );
            }
            col = col.child(args);
            for (i, c) in r.clauses.iter().enumerate() {
                let (ic, color) = if c.unknown {
                    (Lucide::CircleQuestionMark, p.text_subtle)
                } else if c.failed.is_empty() {
                    (Lucide::CircleCheck, p.success)
                } else {
                    (Lucide::CircleX, p.danger)
                };
                let why: SharedString = match c.failed.first() {
                    Some(Part::Arg(k)) => format!("argument {} does not match", k + 1).into(),
                    Some(Part::Guard) => "the guard is false".into(),
                    None if c.unknown => "could not compare every part".into(),
                    None => "matches".into(),
                };
                let path = self.shown.at.as_ref().map(|w| w.path.clone());
                let line = c.line;
                col = col.child(
                    div()
                        .id(("suspect-clause", i))
                        .flex()
                        .items_start()
                        .gap(space::S1_5)
                        .px(space::S1)
                        .py(space::S0_5)
                        .rounded(radius::SM)
                        .when(line.is_some(), |d| {
                            d.cursor_pointer().hover(move |s| s.bg(p.hover))
                        })
                        .child(Icon::new(ic).size(icon::SM).flex_none().text_color(color))
                        .child(
                            div()
                                .w(LINE_COL_W)
                                .flex_none()
                                .text_caption()
                                .text_color(p.text_subtle)
                                .child(line.map(|l| format!("L{l}")).unwrap_or_default()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_small()
                                        .text_color(p.text)
                                        .child(marked(&c.head, &c.marks, &p)),
                                )
                                .child(div().text_caption().text_color(color).child(why)),
                        )
                        .when_some(path.zip(line), |d, (path, line)| {
                            d.on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(CardEvent::Open(path.clone(), line))
                            }))
                        }),
                );
            }
            if let Some((shown, of)) = r.shown.filter(|(s, o)| s < o) {
                col = col.child(
                    div()
                        .text_caption()
                        .text_color(p.text_subtle)
                        .child(format!("Elixir showed {shown} of the {of} clauses.")),
                );
            }
        }
        if let Some(n) = &self.shown.clause_note {
            col = col.child(div().text_small().text_color(p.text_muted).child(n.clone()));
        }
        Some(col)
    }

    fn mismatch(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (pattern, value) = self.shown.mismatch.clone()?;
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let row = |k: &'static str, v: String, c: Hsla| {
            div()
                .flex()
                .gap(space::S2)
                .child(
                    div()
                        .w(LINE_COL_W)
                        .flex_none()
                        .text_caption()
                        .text_color(p.text_subtle)
                        .child(k),
                )
                .child(
                    div()
                        .min_w_0()
                        .font_family(mono.clone())
                        .text_small()
                        .text_color(c)
                        .child(v),
                )
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(space::S1)
                .child(ui::section_label("The Value Against the Pattern", cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::S0_5)
                        .px(space::S2)
                        .py(space::S1)
                        .rounded(radius::SM)
                        .bg(p.inset)
                        .child(row("pattern", pattern, p.text))
                        .child(row("value", value, p.danger)),
                ),
        )
    }

    fn offers(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let mut col = div()
            .flex()
            .flex_col()
            .gap(space::S0_5)
            .child(ui::section_label("Fixes", cx));
        if self.shown.offers.is_empty() {
            return col.child(
                div()
                    .text_small()
                    .text_color(p.text_muted)
                    .child("No fix to offer: the evidence does not point to one edit."),
            );
        }
        for (i, o) in self.shown.offers.iter().enumerate() {
            let sel = i == self.selected;
            let disabled = o.disabled.is_some();
            let ic = match &o.action {
                OfferAction::Edits(_) => Lucide::Wrench,
                OfferAction::Command(_) => Lucide::Play,
                OfferAction::Open(..) => Lucide::ArrowRight,
            };
            // A likely fix says why, unless the suspect above already said the same.
            let said = self.shown.at.as_ref().map(|w| w.label.why.as_str());
            let why: Option<SharedString> =
                o.disabled.clone().map(SharedString::from).or_else(|| {
                    o.label
                        .as_ref()
                        .filter(|l| o.is_likely() && said != Some(l.why.as_str()))
                        .map(|l| l.why.clone().into())
                });
            col = col.child(
                div()
                    .id(("suspect-fix", i))
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .px(space::S2)
                    .py(space::S1)
                    .rounded(radius::SM)
                    .cursor_pointer()
                    .when(sel, |d| d.bg(p.selected))
                    .when(!sel, |d| d.hover(move |s| s.bg(p.hover)))
                    .when(disabled, |d| d.opacity(design::opacity::DISABLED))
                    .child(
                        Icon::new(ic)
                            .size(icon::SM)
                            .flex_none()
                            .text_color(p.text_muted),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_ui()
                                    .text_color(p.text)
                                    .child(with_code(&o.title, &p)),
                            )
                            .when_some(why, |d, w| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_caption()
                                        .text_color(p.text_muted)
                                        .child(with_code(&w, &p)),
                                )
                            }),
                    )
                    .child(ui::spacer())
                    .child(match &o.label {
                        Some(l) => confidence_badge(l, cx),
                        None => ui::badge(o.origin, None, cx),
                    })
                    .when(o.label.is_some(), |d| {
                        d.child(
                            div()
                                .text_caption()
                                .text_color(p.text_subtle)
                                .child(o.origin),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = i;
                        cx.emit(CardEvent::Choose(i));
                    })),
            );
        }
        col
    }

    fn explanation(&self, cx: &mut Context<Self>) -> Option<Div> {
        let e = self.shown.explanation.as_ref()?;
        let p = *design::colors(cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(space::S1)
                .p(space::S2)
                .rounded(radius::MD)
                .bg(Palette::over(p.info_tint, p.raised))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S1_5)
                        .child(
                            Icon::new(Lucide::Lightbulb)
                                .size(icon::SM)
                                .flex_none()
                                .text_color(p.info),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_ui()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(with_code(&format!("In plain words: {}", e.title), &p)),
                        ),
                )
                .child(
                    div()
                        .text_small()
                        .text_color(p.text)
                        .child(with_code(&e.body, &p)),
                ),
        )
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        div()
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S3)
            .py(space::S1_5)
            .border_t_1()
            .border_color(p.border)
            .text_caption()
            .text_color(p.text_subtle)
            .child(ui::kbd("↑↓", cx))
            .child("choose")
            .child(ui::kbd("Enter", cx))
            .child("preview")
            .child(ui::kbd("Esc", cx))
            .child("close")
            .child(ui::spacer())
            .child("Nothing changes until you apply a preview.")
    }
}

impl Render for SuspectCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *design::colors(cx);
        let message = self.shown.message.clone();
        let body = div()
            .id("suspect-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(space::S3)
            .p(space::S3)
            .when(!message.is_empty(), |d| {
                d.child(
                    div()
                        .text_small()
                        .text_color(p.text_muted)
                        .child(with_code(&message, &p)),
                )
            })
            .children(self.location(cx))
            .children(self.clauses(cx))
            .children(self.mismatch(cx))
            .when(!self.shown.notes.is_empty(), |d| {
                d.child(div().flex().flex_col().gap(space::S0_5).children(
                    self.shown.notes.iter().map(|n| {
                        div()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(with_code(n, &p))
                    }),
                ))
            })
            .child(self.offers(cx))
            .children(self.explanation(cx));
        div()
            .id("suspect-card")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &CardNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &CardPrev, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &CardChoose, _, cx| {
                if !this.shown.offers.is_empty() {
                    cx.emit(CardEvent::Choose(this.selected))
                }
            }))
            .on_action(cx.listener(|_, _: &CardClose, _, cx| cx.emit(CardEvent::Close)))
            .occlude()
            .w(CARD_W)
            .max_h(CARD_MAX_H)
            .flex()
            .flex_col()
            .rounded(radius::LG)
            .border_1()
            .border_color(p.border)
            .bg(p.raised)
            .shadow_lg()
            .text_color(p.text)
            .child(self.header(cx))
            .child(body)
            .child(self.footer(cx))
    }
}
