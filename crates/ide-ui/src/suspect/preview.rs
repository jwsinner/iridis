//! A fix's preview (O-02; ADR 0863): C-19's change preview (the files, then one diff of
//! them) for the edits of one offer, with how sure it is and N-01's "why it works", above
//! Cancel and Apply. Apply is the workspace's: each file's buffer takes its edits as one
//! editor edit (one undo step), after checking it is still the text the fix was made on.
//!
//! The diff is made on a worker when the view opens. Enter applies, Escape cancels.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffChangeIndicator, DiffMode, DiffState};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::explain::Explanation;
use ide_mix::generators::ChangeKind;

use super::card::code_text;
use super::{Offer, OfferAction};
use crate::change_preview::{self, FileRow, PreviewFile, RowState};
use crate::design::ui::Tone;
use crate::design::{self, Palette, TypeScale as _, icon, radius, space, ui};

type Lucide = gpui_kit::assets::IconName;

/// The file list's tallest.
const FILES_MAX_H: Pixels = px(140.);

actions!(fix_preview, [PreviewApply, PreviewCancel]);

/// The view's key context.
pub const CONTEXT: &str = "FixPreview";

/// Enter applies, Escape cancels.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", PreviewApply, Some(CONTEXT)),
        KeyBinding::new("escape", PreviewCancel, Some(CONTEXT)),
    ]);
}

/// What the preview asks the workspace for.
pub enum PreviewEvent {
    /// Apply the offer.
    Apply,
    /// Close without applying.
    Cancel,
    /// Open a file of the change at a 1-based line.
    Open(std::path::PathBuf, u32),
}

struct Ready {
    rows: Vec<FileRow>,
    diff: Entity<DiffState>,
}

/// See the module docs.
pub struct FixPreview {
    offer: Offer,
    explanation: Option<Explanation>,
    ready: Option<Ready>,
    /// Why it was refused (a buffer changed since).
    error: Option<SharedString>,
    focus: FocusHandle,
}

impl EventEmitter<PreviewEvent> for FixPreview {}

impl Focusable for FixPreview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FixPreview {
    /// The preview as the journey probe reports it (ADR 0950): the fix, whether its diff is
    /// ready, and why it was refused.
    pub fn journey_json(&self) -> serde_json::Value {
        serde_json::json!({
            "title": self.offer.title,
            "ready": self.ready.as_ref().map(|r| r.rows.len()),
            "error": self.error.as_ref().map(|e| e.as_ref()),
        })
    }
}

impl FixPreview {
    /// The preview of `offer` (its edits are diffed on a worker).
    pub fn new(offer: Offer, explanation: Option<Explanation>, cx: &mut Context<Self>) -> Self {
        let files: Vec<PreviewFile> = match &offer.action {
            OfferAction::Edits(files) => files
                .iter()
                .map(|f| PreviewFile {
                    rel: f.rel.clone(),
                    from: None,
                    kind: ChangeKind::Modified,
                    before: Some(Arc::from(f.before.as_bytes())),
                    after: f.after().map(|a| Arc::from(a.into_bytes())),
                })
                .collect(),
            _ => Vec::new(),
        };
        let task = cx.background_spawn(async move { change_preview::build(&files) });
        cx.spawn(async move |this, cx| {
            let built = task.await;
            this.update(cx, |this, cx| {
                let diff =
                    cx.new(|cx| DiffState::new(built.files, cx).with_mode(DiffMode::Unified));
                this.ready = Some(Ready {
                    rows: built.rows,
                    diff,
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            offer,
            explanation,
            ready: None,
            error: None,
            focus: cx.focus_handle(),
        }
    }

    /// The offer.
    pub fn offer(&self) -> &Offer {
        &self.offer
    }

    /// Apply was refused: say why.
    pub fn refused(&mut self, why: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(why.into());
        cx.notify();
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let o = &self.offer;
        let mut head = div()
            .flex()
            .flex_col()
            .gap(space::S1)
            .px(space::S4)
            .py(space::S3)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(
                        Icon::new(Lucide::Wrench)
                            .size(icon::MD)
                            .text_color(p.accent),
                    )
                    .child(
                        div()
                            .text_ui()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(code_text(&o.title, &p)),
                    )
                    .child(match &o.label {
                        Some(l) => ui::badge(
                            l.confidence.word(),
                            Some(if o.is_likely() {
                                Tone::Warning
                            } else {
                                Tone::Success
                            }),
                            cx,
                        ),
                        None => ui::badge(o.origin, None, cx),
                    })
                    .when(o.label.is_some(), |d| {
                        d.child(
                            div()
                                .text_caption()
                                .text_color(p.text_subtle)
                                .child(format!("from {}", o.origin)),
                        )
                    }),
            );
        if let Some(l) = &o.label {
            head = head.child(
                div()
                    .text_small()
                    .text_color(p.text_muted)
                    .child(code_text(&l.why, &p)),
            );
        }
        if let Some(e) = &self.explanation {
            head = head.child(
                div()
                    .flex()
                    .items_start()
                    .gap(space::S1_5)
                    .mt(space::S1)
                    .p(space::S2)
                    .rounded(radius::MD)
                    .bg(Palette::over(p.info_tint, p.panel))
                    .child(
                        Icon::new(Lucide::Lightbulb)
                            .size(icon::SM)
                            .flex_none()
                            .text_color(p.info),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_small()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(code_text(&format!("Why it works: {}", e.title), &p)),
                            )
                            .child(
                                div()
                                    .text_small()
                                    .text_color(p.text_muted)
                                    .child(code_text(&e.body, &p)),
                            ),
                    ),
            );
        }
        head
    }

    fn files(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let r = self.ready.as_ref()?;
        let p = *design::colors(cx);
        let mut list = div().flex().flex_col();
        let paths: Vec<(std::path::PathBuf, u32)> = match &self.offer.action {
            OfferAction::Edits(files) => files
                .iter()
                .map(|f| (f.path.clone(), f.first_line()))
                .collect(),
            _ => Vec::new(),
        };
        for (i, row) in r.rows.iter().enumerate() {
            let (path, line) = paths.get(i).cloned().unwrap_or_default();
            list = list.child(change_preview::file_row(
                ("fx-file", "fx-check"),
                i,
                row,
                RowState {
                    included: true,
                    locked: true,
                    badge: None,
                    note: None,
                },
                |_: &mut Self, _, _| {},
                move |_: &mut Self, cx| cx.emit(PreviewEvent::Open(path.clone(), line)),
                cx,
            ));
        }
        Some(
            div()
                .id("fx-files")
                .flex_none()
                .max_h(FILES_MAX_H)
                .overflow_y_scroll()
                .px(space::S2)
                .py(space::S1)
                .border_b_1()
                .border_color(p.border)
                .child(list),
        )
    }
}

impl Render for FixPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *design::colors(cx);
        let ready = self.ready.is_some();
        let body: AnyElement = match &self.ready {
            Some(r) => div()
                .flex_1()
                .min_h_0()
                .bg(p.editor)
                .child(
                    Diff::new(&r.diff)
                        .change_indicator(DiffChangeIndicator::Bars)
                        .sticky_header(true),
                )
                .into_any_element(),
            None => div()
                .flex_1()
                .p(space::S4)
                .text_small()
                .text_color(p.text_muted)
                .child("Making the preview…")
                .into_any_element(),
        };
        let note: SharedString = match &self.error {
            Some(e) => e.clone(),
            None => "Applies as one edit per file: Undo takes it back.".into(),
        };
        div()
            .id("fix-preview")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &PreviewApply, _, cx| cx.emit(PreviewEvent::Apply)))
            .on_action(cx.listener(|_, _: &PreviewCancel, _, cx| cx.emit(PreviewEvent::Cancel)))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .text_color(p.text)
            .child(self.header(cx))
            .children(self.files(cx))
            .child(body)
            .child(
                ui::footer(cx)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_small()
                            .text_color(if self.error.is_some() {
                                p.danger
                            } else {
                                p.text_muted
                            })
                            .child(note),
                    )
                    .child(
                        Button::new("fx-cancel")
                            .label("Cancel")
                            .outline()
                            .small()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Cancel))),
                    )
                    .child(
                        Button::new("fx-apply")
                            .label("Apply Fix")
                            .primary()
                            .small()
                            .disabled(!ready || self.error.is_some())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Apply))),
                    ),
            )
    }
}
