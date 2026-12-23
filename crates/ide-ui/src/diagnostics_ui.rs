//! Help → Export Diagnostics (F-05a; ADRs 0631–0633): the files of the archive, each
//! previewable, before anything is saved.
//!
//! The view opens in the editor area at once, with "Collecting…", while a background task
//! reads the logs and settings, runs the toolchain doctor's report and redacts every file
//! (`ide_diag::collect`). The user then reads exactly the bytes the zip will hold: the list
//! on the left, the selected file on the right (only visible lines are laid out, so a 4 MiB
//! log scrolls like a short one). Save Archive… asks where, then writes the zip on a
//! background thread. Nothing is uploaded, ever.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_diag::{Bundle, Inputs};

use crate::design::ui::Tone;
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};

type Lucide = gpui_kit::assets::IconName;

/// The file list's width.
const LIST_W: Pixels = px(300.);
/// One preview line's height and the line-number gutter's width.
const LINE_H: Pixels = px(18.);
const GUTTER_W: Pixels = px(52.);
/// Characters of one preview line that are laid out (the archive keeps all of them).
const LINE_CHARS: usize = 400;

actions!(
    diagnostics_view,
    [CloseDiagnostics, SelectPrevFile, SelectNextFile]
);

const CONTEXT: &str = "DiagnosticsView";

/// Escape closes the view; Up and Down move through the files.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CloseDiagnostics, Some(CONTEXT)),
        KeyBinding::new("up", SelectPrevFile, Some(CONTEXT)),
        KeyBinding::new("down", SelectNextFile, Some(CONTEXT)),
    ]);
}

/// What the view asks the workspace for.
pub enum DiagnosticsEvent {
    /// Back to the editors.
    Close,
}

/// The prepared bundle: the files and, per file, where each line starts.
struct Prepared {
    bundle: Arc<Bundle>,
    lines: Vec<Arc<Vec<u32>>>,
}

enum Stage {
    Collecting,
    Ready,
    Saving,
    Saved(PathBuf),
    Failed(SharedString),
}

/// See the module docs.
pub struct DiagnosticsView {
    focus: FocusHandle,
    stage: Stage,
    prepared: Option<Prepared>,
    selected: usize,
    scroll: UniformListScrollHandle,
    _task: Option<Task<()>>,
}

impl EventEmitter<DiagnosticsEvent> for DiagnosticsView {}

impl Focusable for DiagnosticsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn line_starts(bytes: &[u8]) -> Vec<u32> {
    let mut v = Vec::with_capacity(bytes.len() / 64 + 1);
    v.push(0);
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' && i + 1 < bytes.len() {
            v.push((i + 1) as u32);
        }
    }
    v
}

impl DiagnosticsView {
    /// Starts collecting: `fill` completes the inputs (doctor report, trace) and runs on a
    /// background thread with the redaction and the file reads.
    pub fn new(
        inputs: Inputs,
        fill: impl FnOnce(&mut Inputs) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let task = cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_executor()
                .spawn(async move {
                    let mut inputs = inputs;
                    fill(&mut inputs);
                    let bundle = ide_diag::collect(inputs);
                    let lines = bundle
                        .entries
                        .iter()
                        .map(|e| Arc::new(line_starts(&e.bytes)))
                        .collect();
                    Prepared {
                        bundle: Arc::new(bundle),
                        lines,
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                log::info!(
                    "diagnostics: {} files, {} bytes, {}",
                    prepared.bundle.entries.len(),
                    prepared.bundle.size(),
                    prepared.bundle.counts().summary()
                );
                this.prepared = Some(prepared);
                // Open on the first file with content worth reading, not the README.
                this.selected = usize::from(this.files() > 1);
                this.stage = Stage::Ready;
                cx.notify();
            })
            .ok();
        });
        Self {
            focus: cx.focus_handle(),
            stage: Stage::Collecting,
            prepared: None,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            _task: Some(task),
        }
    }

    fn files(&self) -> usize {
        self.prepared.as_ref().map_or(0, |p| p.bundle.entries.len())
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.files() && i != self.selected {
            self.selected = i;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.prepared else {
            return;
        };
        if matches!(self.stage, Stage::Saving) {
            return;
        }
        let bundle = p.bundle.clone();
        let dir = default_dir();
        let rx = cx.prompt_for_new_path(&dir, Some(&bundle.file_name()));
        self._task = Some(cx.spawn(async move |this, cx| {
            let path = match rx.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(e)) => {
                    this.update(cx, |this, cx| {
                        this.stage =
                            Stage::Failed(format!("Could not ask where to save: {e}").into());
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            this.update(cx, |this, cx| {
                this.stage = Stage::Saving;
                cx.notify();
            })
            .ok();
            let at = path.clone();
            let r = cx
                .background_executor()
                .spawn(async move { bundle.save(&at) })
                .await;
            this.update(cx, |this, cx| {
                this.stage = match r {
                    Ok(()) => {
                        log::info!("diagnostics saved to {}", path.display());
                        Stage::Saved(path)
                    }
                    Err(e) => Stage::Failed(format!("Could not save the archive: {e}").into()),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn render_lines(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(p) = &self.prepared else {
            return Vec::new();
        };
        let (Some(entry), Some(starts)) = (
            p.bundle.entries.get(self.selected),
            p.lines.get(self.selected),
        ) else {
            return Vec::new();
        };
        let pal = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let bytes = &entry.bytes;
        range
            .map(|i| {
                let start = starts[i] as usize;
                let end = starts.get(i + 1).map_or(bytes.len(), |&e| e as usize);
                let raw = std::str::from_utf8(&bytes[start..end]).unwrap_or("");
                let raw = raw.trim_end_matches(['\n', '\r']);
                let shown: SharedString = match raw.char_indices().nth(LINE_CHARS) {
                    Some((cut, _)) => format!("{}…", &raw[..cut]).into(),
                    None => SharedString::from(raw.to_owned()),
                };
                div()
                    .h(LINE_H)
                    .flex()
                    .items_center()
                    .font_family(mono.clone())
                    .text_small()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .w(GUTTER_W)
                            .flex_none()
                            .pr(space::S2)
                            .text_right()
                            .text_color(pal.text_subtle)
                            .child(SharedString::from((i + 1).to_string())),
                    )
                    .child(div().pl(space::S2).text_color(pal.text).child(shown))
                    .into_any_element()
            })
            .collect()
    }

    fn render_list(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let pal = *design::colors(cx);
        let focused = self.focus.contains_focused(window, cx);
        let Some(p) = &self.prepared else {
            return div().into_any_element();
        };
        let rows = p.bundle.entries.iter().enumerate().map(|(i, e)| {
            let selected = i == self.selected;
            let sel = if focused {
                pal.selected
            } else {
                pal.selected_inactive
            };
            let file_icon = if e.name.ends_with(".json") {
                Lucide::Braces
            } else {
                Lucide::FileText
            };
            div()
                .id(("diag-file", i))
                .flex()
                .items_start()
                .gap(space::S2)
                .px(space::S2)
                .py(space::S1_5)
                .rounded(radius::SM)
                .cursor_pointer()
                .when(selected, |d| d.bg(sel))
                .when(!selected, |d| d.hover(move |s| s.bg(pal.hover)))
                .child(
                    Icon::new(file_icon)
                        .size(icon::SM)
                        .flex_none()
                        .mt(space::S0_5)
                        .text_color(pal.text_muted),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .text_ui()
                                .text_color(pal.text)
                                .truncate()
                                .child(SharedString::from(e.name.clone())),
                        )
                        .child(
                            div()
                                .text_caption()
                                .text_color(pal.text_muted)
                                .truncate()
                                .child(SharedString::from(e.detail())),
                        ),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus.clone(), cx);
                    this.select(i, cx)
                }))
        });
        let counts = p.bundle.counts();
        let summary = div()
            .flex_none()
            .m(space::S2)
            .p(space::S3)
            .flex()
            .flex_col()
            .gap(space::S1)
            .rounded(radius::LG)
            .bg(Tone::Success.tint(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .text_ui()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(pal.text)
                    .child(
                        Icon::new(Lucide::ShieldCheck)
                            .size(icon::SM)
                            .text_color(pal.success),
                    )
                    .child("Redacted before you see it"),
            )
            .child(
                div()
                    .text_small()
                    .text_color(pal.text_muted)
                    .child(SharedString::from(format!(
                        "{} files, {} before compression. {}.",
                        p.bundle.entries.len(),
                        ide_diag::human_size(p.bundle.size()),
                        upper_first(&counts.summary())
                    ))),
            )
            .child(div().text_small().text_color(pal.text_muted).child(
                "Secrets, e-mail addresses, your user and computer names, and project and home \
                 paths are replaced. README.txt lists the rules.",
            ));
        div()
            .w(LIST_W)
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(pal.panel)
            .border_r_1()
            .border_color(pal.border)
            .child(ui::panel_header(cx).child("In the Archive"))
            .child(
                div()
                    .id("diag-files")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(space::S1_5)
                    .flex()
                    .flex_col()
                    .gap(space::S0_5)
                    .children(rows),
            )
            .child(summary)
            .into_any_element()
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = *design::colors(cx);
        let Some(p) = &self.prepared else {
            return div().into_any_element();
        };
        let Some(entry) = p.bundle.entries.get(self.selected) else {
            return div().into_any_element();
        };
        let count = p.lines.get(self.selected).map_or(0, |l| l.len());
        let header = ui::panel_header(cx)
            .child(
                div()
                    .text_color(pal.text)
                    .child(SharedString::from(entry.name.clone())),
            )
            .child(
                div()
                    .text_small()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(pal.text_muted)
                    .truncate()
                    .child(SharedString::from(format!("— {}", entry.about))),
            )
            .child(ui::spacer())
            .when(entry.counts.total() > 0, |d| {
                d.child(ui::badge(
                    SharedString::from(entry.counts.summary()),
                    Some(Tone::Success),
                    cx,
                ))
            })
            .when(entry.cut_from.is_some(), |d| {
                d.child(ui::badge("last 4 MB", Some(Tone::Warning), cx))
            });
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(pal.editor)
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .py(space::S1)
                    .child(
                        uniform_list("diag-preview", count, cx.processor(Self::render_lines))
                            .with_horizontal_sizing_behavior(
                                ListHorizontalSizingBehavior::Unconstrained,
                            )
                            .size_full()
                            .track_scroll(&self.scroll),
                    )
                    .vertical_scrollbar(&self.scroll)
                    .horizontal_scrollbar(&self.scroll),
            )
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = *design::colors(cx);
        let bar = ui::footer(cx);
        let note = |icon_name: Lucide, color: Hsla, text: SharedString| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(space::S1_5)
                .text_color(color)
                .child(Icon::new(icon_name).size(icon::SM).flex_none())
                .child(div().truncate().child(text))
        };
        let close = Button::new("diag-cancel")
            .label("Cancel")
            .ghost()
            .small()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DiagnosticsEvent::Close)));
        match &self.stage {
            Stage::Collecting => bar
                .child(note(
                    Lucide::Hourglass,
                    pal.text_muted,
                    "Collecting and redacting…".into(),
                ))
                .child(close)
                .into_any_element(),
            Stage::Ready | Stage::Saving | Stage::Failed(_) => {
                let (n, color, text): (Lucide, Hsla, SharedString) = match &self.stage {
                    Stage::Failed(e) => (Lucide::ShieldAlert, pal.danger, e.clone()),
                    _ => (
                        Lucide::Info,
                        pal.text_muted,
                        "The archive is saved on this computer. Iridis never uploads it; attach it to an issue yourself."
                            .into(),
                    ),
                };
                let saving = matches!(self.stage, Stage::Saving);
                bar.child(note(n, color, text))
                    .child(close)
                    .child(
                        Button::new("diag-save")
                            .label(if saving {
                                "Saving…"
                            } else {
                                "Save Archive…"
                            })
                            .icon(Icon::new(Lucide::ArrowDownToLine))
                            .primary()
                            .small()
                            .loading(saving)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                    .into_any_element()
            }
            Stage::Saved(path) => {
                let reveal = path.clone();
                bar.child(note(
                    Lucide::CircleCheck,
                    pal.success,
                    format!("Saved {}", path.display()).into(),
                ))
                .child(
                    Button::new("diag-reveal")
                        .label(if cfg!(target_os = "macos") {
                            "Show in Finder"
                        } else {
                            "Show in Folder"
                        })
                        .outline()
                        .small()
                        .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                )
                .child(
                    Button::new("diag-done")
                        .label("Done")
                        .primary()
                        .small()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DiagnosticsEvent::Close))),
                )
                .into_any_element()
            }
        }
    }
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Where the save dialog starts: Downloads if there is one, else the home directory.
fn default_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dl = home.join("Downloads");
    if dl.is_dir() { dl } else { home }
}

impl Render for DiagnosticsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = *design::colors(cx);
        let header = div()
            .h(size::TAB_STRIP)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S3)
            .bg(pal.chrome)
            .border_b_1()
            .border_color(pal.border)
            .child(
                Icon::new(Lucide::FileArchive)
                    .size(icon::MD)
                    .text_color(pal.text_muted),
            )
            .child(
                div()
                    .text_title()
                    .text_color(pal.text)
                    .child("Export Diagnostics"),
            )
            .child(
                div()
                    .text_small()
                    .text_color(pal.text_muted)
                    .truncate()
                    .child("Review every file, then save the archive. Nothing is uploaded."),
            )
            .child(ui::spacer())
            .child(
                ui::icon_button("diag-close", IconName::Close, "Close (Escape)", cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DiagnosticsEvent::Close))),
            );
        let body: AnyElement = match &self.stage {
            Stage::Collecting => ui::empty_state(
                Lucide::Hourglass,
                "Collecting Diagnostics",
                "Reading the logs and settings and removing secrets, names and paths. This \
                 takes a moment.",
                cx,
            )
            .into_any_element(),
            _ => div()
                .size_full()
                .flex()
                .child(self.render_list(window, cx))
                .child(self.render_preview(cx))
                .into_any_element(),
        };
        div()
            .id("diagnostics-view")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|_, _: &CloseDiagnostics, _, cx| cx.emit(DiagnosticsEvent::Close)),
            )
            .on_action(cx.listener(|this, _: &SelectPrevFile, _, cx| {
                let i = this.selected.saturating_sub(1);
                this.select(i, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectNextFile, _, cx| {
                let i = this.selected + 1;
                this.select(i, cx)
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(pal.editor)
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
            .child(self.render_footer(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::line_starts;

    #[test]
    fn line_starts_index_every_line() {
        assert_eq!(line_starts(b""), vec![0]);
        assert_eq!(line_starts(b"a\nbc\n"), vec![0, 2]);
        assert_eq!(line_starts(b"a\n\nb"), vec![0, 2, 3]);
    }
}
