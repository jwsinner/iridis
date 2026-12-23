//! The W2 failure panel (TE-03, D-03 GUI; ADR 0273): one test's latest result as
//! `ide_exunit::FailureView` describes it.
//!
//! Top to bottom: the header (status, module and test, `file:line` as a link, duration,
//! seed, tags, run), the rerun actions with their exact commands and the TE-04 caveat,
//! **Copy reproduction**; per failure the assertion (message, code, left/right with the
//! changed tokens highlighted and the diff's limits said), or ExUnit's formatted failure
//! when the shape is not an assertion; the stack frames grouped by side (project frames
//! prominent and clickable, dependencies and Elixir/OTP dimmed, dependency frames
//! clickable when the file exists); captured logs and console output with their
//! truncation markers. Everything shown is bounded by the core (`Limits`).

use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_exunit::cockpit::{DiffSpan, DiffStatus, SpanKind};
use ide_exunit::{FailureView, FrameClass, RerunCommand, Status};

/// A click handler of the panel.
pub type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// What the panel's buttons and links ask for.
#[derive(Clone)]
pub enum PanelAction {
    /// Open this file at this one-based line.
    Open(PathBuf, u32),
    /// Run this rerun command.
    Rerun(RerunCommand, SharedString),
    /// Put this text on the clipboard.
    Copy(SharedString, &'static str),
    /// Show this text as readable output (O-01), titled.
    Readable(SharedString, &'static str),
    /// Go to Suspect for the failure (O-02): the line below the test, with its fixes.
    Suspect,
}

/// Renders `v`; `act` turns a panel action into a click handler. `notes` are the plain-
/// language explanations of `v.failures`, by index (N-01; empty until they are made).
pub fn render(
    v: &FailureView,
    act: &dyn Fn(PanelAction) -> Handler,
    trusted_reason: Option<&SharedString>,
    notes: &[Option<crate::learn_ui::explain::FailureNote>],
    cx: &App,
) -> AnyElement {
    let t = cx.theme();
    let (fg, muted, danger, success, warn, border, mono, link) = (
        t.foreground,
        t.muted_foreground,
        t.danger,
        t.success,
        t.warning,
        t.border,
        t.mono_font_family.clone(),
        t.link,
    );
    let changed_bg = danger.opacity(0.25);
    let changed_bg_right = success.opacity(0.25);
    let (status_word, status_color) = match &v.status {
        Status::Passed => ("PASS", success),
        Status::Failed => ("FAIL", danger),
        Status::Invalid(_) => ("INVALID", danger),
        Status::Skipped(_) => ("SKIPPED", warn),
        Status::Excluded(_) => ("EXCLUDED", muted),
        Status::Interrupted => ("INTERRUPTED", warn),
        Status::NotRun => ("NOT RUN", muted),
        _ => ("?", muted),
    };
    let mut col = div().flex().flex_col().gap_2().p_3().text_ui();

    // Header.
    let title = match &v.describe {
        Some(d) => format!("{} — {d}: {}", v.module, strip_test(&v.name, d)),
        None => format!("{} — {}", v.module, strip_test(&v.name, "")),
    };
    col = col.child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .px_1()
                    .rounded(radius::SM)
                    .bg(status_color.opacity(0.2))
                    .text_color(status_color)
                    .font_weight(FontWeight::BOLD)
                    .text_small()
                    .child(status_word),
            )
            .child(div().font_semibold().text_color(fg).child(title)),
    );
    let mut meta = div()
        .flex()
        .flex_wrap()
        .gap_3()
        .text_small()
        .text_color(muted);
    if let (Some(file), Some(path)) = (&v.file, &v.path) {
        let line = v.line.unwrap_or(1);
        meta = meta.child(
            div()
                .id("fail-loc")
                .role(Role::Link)
                .aria_label(SharedString::from(format!("{file}:{line}")))
                .text_color(link)
                .cursor_pointer()
                .font_family(mono.clone())
                .child(format!("{file}:{line}"))
                .on_click(act(PanelAction::Open(path.clone(), line)))
                .test_support(),
        );
    }
    meta = meta.child(format!("{} ", super::nav::fmt_us(v.time_us)));
    meta = meta.child(match v.seed {
        Some(s) => format!("Seed: {s}   MIX_ENV=test"),
        None => "Seed: unknown (the run is no longer kept)".to_owned(),
    });
    {
        let tags: Vec<String> = v
            .tags
            .iter()
            .filter(|(_, val)| val != "nil")
            .map(|(k, val)| {
                if val == "true" {
                    k.clone()
                } else {
                    format!("{k}: {val}")
                }
            })
            .collect();
        if !tags.is_empty() {
            meta = meta.child(format!("Tags: {}", tags.join(", ")));
        }
    }
    col = col.child(meta);

    // Actions (TE-04).
    let mut actions = div().flex().flex_wrap().items_center().gap_2();
    if !v.failures.is_empty() {
        actions = actions.child(button(
            "fail-suspect",
            IconName::Crosshair,
            "Go to Suspect".into(),
            Some("The project line below the test that failed, with its fixes (F4)".into()),
            Some(act(PanelAction::Suspect)),
            cx,
        ));
    }
    if let Some((path, line)) = v
        .failures
        .iter()
        .find_map(|f| f.first_project_frame.and_then(|i| f.frames.get(i)))
        .and_then(|fr| fr.path.clone().zip(fr.frame.line))
    {
        actions = actions.child(button(
            "fail-open-assertion",
            IconName::ArrowRight,
            "Open assertion".into(),
            None,
            Some(act(PanelAction::Open(path, line))),
            cx,
        ));
    }
    for (id, cmd, what) in [
        ("fail-rerun-test", v.rerun_test.as_ref(), "Rerun test"),
        (
            "fail-rerun-selection",
            v.rerun_selection.as_ref(),
            "Rerun original run",
        ),
    ] {
        if let Some(cmd) = cmd {
            let label: SharedString = format!("{what} (seed {})", cmd.seed).into();
            let mut tip = format!("{}\nin {}", cmd.display(), cmd.request.cwd.display());
            if let Some(n) = &cmd.note {
                tip.push_str("\nNote: ");
                tip.push_str(n);
            }
            let handler = match trusted_reason {
                Some(why) => {
                    tip = format!("Disabled: {why}\n{tip}");
                    None
                }
                None => Some(act(PanelAction::Rerun(cmd.clone(), label.clone()))),
            };
            actions = actions.child(button(
                id,
                IconName::RotateCcw,
                label,
                Some(tip.into()),
                handler,
                cx,
            ));
        }
    }
    if let Some(r) = &v.reproduction {
        actions = actions.child(button(
            "fail-copy-repro",
            IconName::Copy,
            "Copy reproduction".into(),
            Some(r.clone().into()),
            Some(act(PanelAction::Copy(
                r.clone().into(),
                "Reproduction copied",
            ))),
            cx,
        ));
    }
    col = col.child(actions);
    if v.rerun_test.is_some() || v.rerun_selection.is_some() {
        col = col.child(div().text_small().text_color(muted).child(v.rerun_caveat));
    }
    if let Some(cmd) = &v.rerun_test {
        col = col.child(
            div()
                .text_small()
                .font_family(mono.clone())
                .text_color(muted)
                .child(format!("$ {}", cmd.display())),
        );
    }

    // Failures.
    for (fi, f) in v.failures.iter().enumerate() {
        let mut fb = div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(border);
        let head = match (&f.exception, &f.message) {
            (Some(e), Some(m)) if f.assertion.is_none() => format!("{} ({e}): {m}", f.kind),
            (Some(e), _) => format!("{} ({e})", f.kind),
            (None, Some(m)) => format!("{}: {m}", f.kind),
            (None, None) => f.kind.clone(),
        };
        fb = fb.child(div().text_small().text_color(muted).child(head));
        if let Some(a) = &f.assertion {
            if let Some(m) = &a.assertion.message {
                fb = fb.child(div().text_color(danger).child(m.clone()));
            }
            if let Some(e) = &a.assertion.expr {
                fb = fb.child(code_block(&mono, border, e.clone().into(), Vec::new()));
            }
            let note = match a.diff.status {
                DiffStatus::Complete => None,
                DiffStatus::ValuesCut => Some(
                    "The test VM cut a value at its size bound: the end of the diff may differ \
                     from the real value.",
                ),
                DiffStatus::TooLarge => {
                    Some("The values are too large to diff (over 4,096 tokens); shown as sent.")
                }
                DiffStatus::NoValues => None,
            };
            // ExUnit's own words: which side is expected depends on how the test was
            // written (`assert actual == expected` is the usual order; ADR 0698).
            for (label, val, spans, bg) in [
                ("left", &a.assertion.left, &a.diff.left, changed_bg),
                ("right", &a.assertion.right, &a.diff.right, changed_bg_right),
            ] {
                if let Some(val) = val {
                    fb = fb.child(div().text_small().text_color(muted).child(label));
                    fb = fb.child(code_block(
                        &mono,
                        border,
                        val.clone().into(),
                        highlights(val, spans, bg),
                    ));
                }
            }
            if let Some(n) = note {
                fb = fb.child(div().text_small().text_color(warn).child(n));
            }
        } else if let Some(text) = &v.formatted {
            fb = fb.child(
                div()
                    .text_small()
                    .text_color(muted)
                    .child("ExUnit's report:"),
            );
            fb = fb.child(code_block(&mono, border, text.clone().into(), Vec::new()));
        }
        if let Some(Some(note)) = notes.get(fi) {
            fb = fb.child(crate::learn_ui::explain::note_card(fi, note, cx));
        }
        // Frames by side.
        if !f.frames.is_empty() {
            fb = fb.child(div().text_small().text_color(muted).child("Stack"));
            let mut frames = div().flex().flex_col();
            for (i, fr) in f.frames.iter().enumerate() {
                let (side, prominent) = match &fr.class {
                    FrameClass::Project(app) => (format!("project · {app}"), true),
                    FrameClass::Dependency(dep) => (format!("dependency · {dep}"), false),
                    FrameClass::Toolchain(app) => (format!("Elixir/OTP · {app}"), false),
                    FrameClass::Unknown => ("unknown".to_owned(), false),
                };
                let loc = match (&fr.frame.file, fr.frame.line) {
                    (Some(file), Some(l)) => format!("{file}:{l}"),
                    (Some(file), None) => file.clone(),
                    _ => String::new(),
                };
                let target = fr.path.clone().map(|p| (p, fr.frame.line.unwrap_or(1)));
                let first = f.first_project_frame == Some(i);
                let row = div()
                    .id(("frame", fi * 1000 + i))
                    .when(target.is_some(), |d| d.role(Role::Link))
                    .flex()
                    .gap_2()
                    .text_small()
                    .font_family(mono.clone())
                    .text_color(if prominent { fg } else { muted })
                    .when(first, |d| d.font_weight(FontWeight::BOLD))
                    .child(div().w(px(150.)).flex_none().truncate().child(side))
                    .child(div().flex_1().min_w_0().truncate().child(fr.label.clone()))
                    .child(
                        div()
                            .flex_none()
                            .when(target.is_some(), |d| d.text_color(link).cursor_pointer())
                            .child(loc),
                    )
                    .when_some(target, |d, (p, l)| d.on_click(act(PanelAction::Open(p, l))));
                frames = frames.child(row.test_support());
            }
            fb = fb.child(frames);
        }
        col = col.child(fb);
    }
    if v.failures.is_empty()
        && let Some(text) = &v.formatted
    {
        col = col.child(code_block(&mono, border, text.clone().into(), Vec::new()));
    }

    // Logs and console.
    if !v.logs.text.is_empty() {
        col = col.child(
            div()
                .flex()
                .gap_2()
                .text_small()
                .text_color(muted)
                .child("Captured log")
                .child(
                    div()
                        .id("failure-log-readable")
                        .text_color(link)
                        .cursor_pointer()
                        .child("Open as Readable Output")
                        .on_click(act(PanelAction::Readable(
                            v.logs.text.clone().into(),
                            "Captured Log",
                        ))),
                ),
        );
        if let Some(m) = v.logs.marker() {
            col = col.child(div().text_small().text_color(warn).child(m));
        }
        col = col.child(code_block(
            &mono,
            border,
            v.logs.text.clone().into(),
            Vec::new(),
        ));
    }
    if let Some(c) = v.console.as_ref().filter(|c| !c.text.trim().is_empty()) {
        col = col.child(
            div()
                .flex()
                .gap_2()
                .text_small()
                .text_color(muted)
                .child("Console output while it ran")
                .child(
                    div()
                        .id("failure-console-readable")
                        .text_color(link)
                        .cursor_pointer()
                        .child("Open as Readable Output")
                        .on_click(act(PanelAction::Readable(
                            c.text.clone().into(),
                            "Test Console Output",
                        ))),
                )
                .when(!v.console_exclusive, |d| {
                    d.child(
                        div()
                            .text_color(warn)
                            .child("(may include other tests' output)"),
                    )
                }),
        );
        if let Some(m) = c.marker() {
            col = col.child(div().text_small().text_color(warn).child(m));
        }
        col = col.child(code_block(
            &mono,
            border,
            strip_ansi(&c.text).into(),
            Vec::new(),
        ));
    }
    if !v.truncated.is_empty() {
        col = col.child(div().text_small().text_color(warn).child(format!(
            "Cut by the test VM's bounds: {}",
            v.truncated.join(", ")
        )));
    }
    col.into_any_element()
}

fn button(
    id: &'static str,
    icon: IconName,
    label: SharedString,
    tip: Option<SharedString>,
    on_click: Option<Handler>,
    cx: &App,
) -> AnyElement {
    let t = cx.theme();
    let (fg, muted, border, hover) = (t.foreground, t.muted_foreground, t.border, t.list_hover);
    let enabled = on_click.is_some();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py(px(2.))
        .rounded(radius::SM)
        .border_1()
        .border_color(border)
        .text_small()
        .text_color(if enabled { fg } else { muted })
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
        .child(Icon::new(icon).xsmall())
        .child(label)
        .when_some(tip, |d, tip| {
            d.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
        })
        .when_some(on_click, |d, f| d.on_click(f))
        .test_support()
        .into_any_element()
}

fn code_block(
    mono: &SharedString,
    border: Hsla,
    text: SharedString,
    hl: Vec<(std::ops::Range<usize>, HighlightStyle)>,
) -> Div {
    div()
        .p_2()
        .rounded(radius::MD)
        .border_1()
        .border_color(border)
        .font_family(mono.clone())
        .text_small()
        .whitespace_normal()
        .child(StyledText::new(text).with_highlights(hl))
}

/// Background highlights for the changed spans of `val` (at character boundaries).
fn highlights(
    val: &str,
    spans: &[DiffSpan],
    bg: Hsla,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    spans
        .iter()
        .filter(|s| s.kind == SpanKind::Changed && s.end > s.start)
        .filter_map(|s| {
            let (a, b) = (s.start as usize, s.end as usize);
            (b <= val.len() && val.is_char_boundary(a) && val.is_char_boundary(b)).then(|| {
                (
                    a..b,
                    HighlightStyle {
                        background_color: Some(bg),
                        ..HighlightStyle::default()
                    },
                )
            })
        })
        .collect()
}

/// `"test rejects archived"` → `"rejects archived"` (and the describe prefix).
fn strip_test<'a>(name: &'a str, describe: &str) -> &'a str {
    let n = name.strip_prefix("test ").unwrap_or(name);
    if describe.is_empty() {
        return n;
    }
    n.strip_prefix(describe)
        .and_then(|r| r.strip_prefix(' '))
        .unwrap_or(n)
}

/// The view as TEST RESULTS, its "In plain words" notes, Go to Suspect and the readable
/// views may use it (ADR 1000): every value the test VM reported masked by the rule the
/// debugger and O-01 use ([`ide_output::mask`]): the failures' messages, the assertion's
/// code and sides (the diff is made again on the masked sides), ExUnit's report, the
/// captured log, the console (its colours removed first) and the tags. Built once per view,
/// off the UI thread, so the raw values never reach the UI's state.
pub fn masked(mut v: FailureView) -> FailureView {
    use ide_output::mask::mask_text;
    use std::borrow::Cow;
    fn mask_in(s: &mut String) -> bool {
        match mask_text(s) {
            Cow::Owned(m) => {
                *s = m;
                true
            }
            Cow::Borrowed(_) => false,
        }
    }
    let mask_opt = |s: &mut Option<String>| s.as_mut().is_some_and(mask_in);
    for f in &mut v.failures {
        mask_opt(&mut f.message);
        if let Some(a) = &mut f.assertion {
            let x = &mut a.assertion;
            mask_opt(&mut x.message);
            mask_opt(&mut x.expr);
            mask_opt(&mut x.context);
            let left = mask_opt(&mut x.left);
            let right = mask_opt(&mut x.right);
            if left || right {
                a.diff = ide_exunit::cockpit::value_diff(
                    &a.assertion,
                    &v.truncated,
                    ide_exunit::Limits::default().diff_tokens,
                );
            }
        }
    }
    mask_opt(&mut v.formatted);
    mask_in(&mut v.logs.text);
    if let Some(c) = &mut v.console {
        let plain = strip_ansi(&c.text);
        c.text = mask_text(&plain).into_owned();
    }
    for (_, val) in &mut v.tags {
        mask_in(val);
    }
    v
}

/// Removes ANSI escape sequences (colored ExUnit output).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.peek() == Some(&'[') {
                it.next();
                for d in it.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{masked, strip_ansi, strip_test};
    use ide_exunit::cockpit::{AssertionView, Bounded, FailureDetail, value_diff};
    use ide_exunit::{FailureView, Status};

    #[test]
    fn names_and_ansi() {
        assert_eq!(strip_test("test rejects archived", ""), "rejects archived");
        assert_eq!(
            strip_test("test deposit adds money", "deposit"),
            "adds money"
        );
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m ok"), "red ok");
    }

    fn view(left: &str, message: &str) -> FailureView {
        let a = ide_exunit::event::Assertion {
            message: Some("Assertion with == failed".into()),
            expr: Some("assert Shop.login(params) == %{password: \"expected\"}".into()),
            left: Some(left.into()),
            right: Some("%{password: \"expected\"}".into()),
            doctest: None,
            context: None,
        };
        FailureView {
            module: "ShopTest".into(),
            name: "test login".into(),
            describe: None,
            file: None,
            path: None,
            line: None,
            status: Status::Failed,
            time_us: 0,
            seed: None,
            tags: vec![("api_key".into(), "\"k\"".into())],
            run_id: 1,
            failures: vec![FailureDetail {
                kind: "error".into(),
                exception: Some("FunctionClauseError".into()),
                message: Some(message.into()),
                assertion: Some(AssertionView {
                    diff: value_diff(&a, &[], 4096),
                    assertion: a,
                }),
                frames: Vec::new(),
                first_project_frame: None,
            }],
            formatted: Some(format!("** (FunctionClauseError) {message}")),
            logs: Bounded {
                text: "[info] login token=abc123".into(),
                ..Bounded::default()
            },
            console: Some(Bounded {
                text: "\u{1b}[32mpassword: \"pw1\"\u{1b}[0m".into(),
                ..Bounded::default()
            }),
            console_exclusive: true,
            truncated: Vec::new(),
            rerun_test: None,
            rerun_selection: None,
            rerun_caveat: "",
            reproduction: None,
        }
    }

    #[test]
    fn every_reported_value_is_masked() {
        let msg = "no function clause matching in Shop.login/1\n\nThe following arguments were given to Shop.login/1:\n\n    # 1\n    %{password: \"hunter2\"}\n";
        let v = masked(view("%{password: \"hunter2\", id: 1}", msg));
        let all = format!("{v:?}");
        for secret in ["hunter2", "abc123", "pw1", "\"k\"", "expected"] {
            assert!(!all.contains(secret), "{secret} shown: {all}");
        }
        let f = &v.failures[0];
        assert!(
            f.message
                .as_deref()
                .unwrap()
                .contains("%{password: **masked**}")
        );
        let a = f.assertion.as_ref().unwrap();
        assert_eq!(
            a.assertion.left.as_deref(),
            Some("%{password: **masked**, id: 1}")
        );
        // The diff is over the masked sides: its spans cover them exactly.
        let covered: u32 = a.diff.left.iter().map(|s| s.end - s.start).sum();
        assert_eq!(covered as usize, a.assertion.left.as_deref().unwrap().len());
        // Masking again changes nothing.
        let again = masked(v.clone());
        assert_eq!(format!("{again:?}"), all);
    }
}
