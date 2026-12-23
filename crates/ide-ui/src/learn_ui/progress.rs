//! The Learn Elixir progress strip at the top of TESTS (N-01; ADR 0699): "3 of 8 solved",
//! a bar, and the exercises with their state, the file to edit and the guide and API
//! pages.
//!
//! The strip appears only in a project with the learning exercises (the first exercise's
//! test file is in the catalog). Its state comes from the catalog the navigator already
//! aggregates, in the same pass, so it costs one walk over the test nodes per change.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, relative,
};
use ide_exunit::{Catalog, ResultStatus};
use ide_mix::new_project::learn::{self, EXERCISES, Exercise, Progress, State};

use crate::design::{TypeScale as _, colors, icon, radius, size, space};

/// What the strip shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LearnProgress {
    /// The app's directory (the exercise paths are relative to it).
    pub dir: PathBuf,
    /// The app's name (the code files are under `lib/<app>/`).
    pub app: String,
    /// Each exercise and its state.
    pub progress: Progress,
}

impl LearnProgress {
    /// Where exercise `e`'s answer goes.
    pub fn code_file(&self, e: &Exercise) -> PathBuf {
        self.dir.join(e.code_file(&self.app))
    }
}

/// The progress of the learning exercises in `c`, or `None` when the project has none.
pub(crate) fn compute(c: &Catalog) -> Option<LearnProgress> {
    let first = c
        .files()
        .iter()
        .find(|f| f.discovered && f.rel == EXERCISES[0].test_file)?;
    let app = first.app;
    let entry = c.app(app);
    let present = |rel: &str| {
        c.files()
            .iter()
            .any(|f| f.app == app && f.discovered && f.rel == rel)
    };
    let results = c
        .nodes()
        .iter()
        .filter(|n| n.alive && n.is_test())
        .filter_map(|n| {
            let f = c.file(n.file()?);
            let r = n.result.as_ref().and_then(|r| passed(r.status));
            (f.app == app).then_some((f.rel.as_str(), r))
        });
    let progress = learn::progress(present, results);
    Some(LearnProgress {
        dir: entry.dir.clone(),
        app: entry.name.clone(),
        progress,
    })
}

fn passed(s: ResultStatus) -> Option<bool> {
    match s {
        ResultStatus::Passed => Some(true),
        s if s.is_failure() => Some(false),
        _ => None,
    }
}

/// A click handler of the strip.
pub(crate) type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The strip: a header row (toggles the list) with the summary and the bar, then, when
/// `open`, one row per exercise. `toggle` and `open_file` make the handlers.
pub(crate) fn strip(
    lp: &LearnProgress,
    open: bool,
    toggle: Handler,
    open_file: &dyn Fn(PathBuf) -> Handler,
    cx: &App,
) -> AnyElement {
    let p = colors(cx);
    let (solved, total) = (lp.progress.solved(), lp.progress.total());
    let fraction = if total == 0 {
        0.
    } else {
        solved as f32 / total as f32
    };
    let done = total > 0 && solved == total;
    let hover = p.hover;
    let head = div()
        .id("learn-progress")
        .role(Role::Button)
        .aria_label(SharedString::from(format!(
            "Learn Elixir: {}",
            lp.progress.summary()
        )))
        .flex()
        .items_center()
        .gap(space::S2)
        .px(space::S3)
        .h(size::ROW)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(icon::XS)
            .text_color(p.text_muted),
        )
        .child(
            Icon::new(IconName::GraduationCap)
                .size(icon::SM)
                .text_color(p.accent),
        )
        .child(
            div()
                .text_small()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .child("Learn Elixir"),
        )
        .child(
            div()
                .text_small()
                .text_color(if done { p.success } else { p.text_muted })
                .child(lp.progress.summary()),
        )
        .child(
            div()
                .flex_1()
                .h(size::INDICATOR)
                .rounded(radius::FULL)
                .bg(p.chip)
                .child(
                    div()
                        .h_full()
                        .w(relative(fraction))
                        .rounded(radius::FULL)
                        .bg(if done { p.success } else { p.accent }),
                ),
        )
        .on_click(toggle)
        .test_support();
    let mut col = div()
        .flex()
        .flex_col()
        .border_b_1()
        .border_color(p.border)
        .child(head);
    if !open {
        return col.into_any_element();
    }
    let next = lp.progress.next().map(|e| e.number);
    for (e, s) in &lp.progress.exercises {
        let (icon_name, color, word) = match s {
            State::Solved => (IconName::CircleCheck, p.success, "solved"),
            State::Unsolved => (IconName::CircleX, p.danger, "not solved yet"),
            State::NotRun => (IconName::Circle, p.text_muted, "not run yet"),
        };
        let is_next = next == Some(e.number);
        let file = lp.code_file(e);
        let link = |id: usize, l: learn::Link| {
            let url = l.url;
            div()
                .id(("learn-link", id))
                .role(Role::Link)
                .aria_label(SharedString::new_static(l.label))
                .flex_none()
                .text_caption()
                .text_color(p.link)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(l.label)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(url);
                })
                .test_support()
        };
        let row = div()
            .id(("learn-ex", usize::from(e.number)))
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "Exercise {}: {}, {word}",
                e.number, e.title
            )))
            .flex()
            .items_center()
            .gap(space::S2)
            .pl(space::S6)
            .pr(space::S3)
            .h(size::ROW)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(Icon::new(icon_name).size(icon::XS).text_color(color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_small()
                    .text_color(p.text)
                    .when(is_next, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(format!("{}. {}", e.number, e.title)),
            )
            .child(link(usize::from(e.number) * 2, e.guide))
            .child(link(usize::from(e.number) * 2 + 1, e.reference))
            .on_click(open_file(file))
            .test_support();
        col = col.child(row);
    }
    col.into_any_element()
}
