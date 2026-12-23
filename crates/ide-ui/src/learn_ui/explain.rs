//! How an explanation is shown (N-01; ADR 0696): the diagnostic popover's Markdown, and
//! the "In plain words" card under a failure in TEST RESULTS.
//!
//! The card's notes are made once per failure view, off the UI thread
//! ([`failure_notes`] reads the source line of the frame that raised, to tell a `^` pin
//! from a plain mismatch); drawing them is a few elements.

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{
    App, Div, FontWeight, HighlightStyle, InteractiveElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, TestSupportExt as _,
    div,
};
use ide_exunit::FailureView;
use ide_mix::explain::{Explanation, Report, explain};

use crate::design::{Palette, TypeScale as _, colors, icon, radius, space};

/// A source file larger than this is not read for its line (the note then goes without
/// the code; a pin is still recognised from ExUnit's own wording).
const SOURCE_MAX: u64 = 1 << 20;

/// The card under one failure.
#[derive(Clone, Debug)]
pub(crate) struct FailureNote {
    /// What to say.
    pub e: Explanation,
    /// The fix on the raising line, when one applies.
    pub preview: Option<Preview>,
}

/// One note per failure of `v` (`None` where the error is not one `ide_mix::explain`
/// knows). Reads files: call it off the UI thread.
pub(crate) fn failure_notes(v: &FailureView) -> Vec<Option<FailureNote>> {
    v.failures
        .iter()
        .map(|f| {
            let module = f.exception.as_deref()?;
            let assertion = f.assertion.as_ref().map(|a| &a.assertion);
            let message = f
                .message
                .as_deref()
                .or_else(|| assertion.and_then(|a| a.message.as_deref()))
                .unwrap_or_default();
            let line = f
                .first_project_frame
                .and_then(|i| f.frames.get(i))
                .and_then(|fr| source_line(fr.path.as_deref()?, fr.frame.line?));
            let code = assertion
                .and_then(|a| a.expr.as_deref())
                .or(line.as_deref());
            let e = explain(&Report::Exception {
                module,
                message,
                code,
            })?;
            let preview = preview(&e, line.as_deref());
            Some(FailureNote { e, preview })
        })
        .collect()
}

/// Line `line` (one-based) of `path`, if the file is small enough to read.
fn source_line(path: &std::path::Path, line: u32) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > SOURCE_MAX {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .nth(line.checked_sub(1)? as usize)
        .map(str::to_owned)
}

/// `text` without its Markdown code-span backticks, and where the spans were.
pub(crate) fn code_spans(text: &str) -> (String, Vec<Range<usize>>) {
    let mut out = String::with_capacity(text.len());
    let mut spans = Vec::new();
    let mut open: Option<usize> = None;
    for c in text.chars() {
        if c == '`' {
            match open.take() {
                Some(start) => spans.push(start..out.len()),
                None => open = Some(out.len()),
            }
        } else {
            out.push(c);
        }
    }
    (out, spans)
}

/// The "In plain words" card: title, paragraph, the fix or the example, the links.
pub(crate) fn note_card(ix: usize, note: &FailureNote, cx: &App) -> Div {
    let p = colors(cx);
    let mono = gpui_kit::component::ActiveTheme::theme(cx)
        .mono_font_family
        .clone();
    let (body, spans) = code_spans(&note.e.body);
    let code_bg = p.chip;
    let hl: Vec<(Range<usize>, HighlightStyle)> = spans
        .into_iter()
        .map(|r| {
            (
                r,
                HighlightStyle {
                    background_color: Some(code_bg),
                    ..Default::default()
                },
            )
        })
        .collect();
    let code = |text: String| {
        div()
            .px(space::S2)
            .py(space::S1)
            .rounded(radius::SM)
            .bg(p.inset)
            .font_family(mono.clone())
            .text_small()
            .text_color(p.text)
            .child(text)
    };
    let mut card = div()
        .flex()
        .flex_col()
        .gap(space::S1_5)
        .p(space::S3)
        .rounded(radius::MD)
        .bg(Palette::over(p.info_tint, p.panel))
        .border_1()
        .border_color(p.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::S1_5)
                .child(
                    Icon::new(IconName::Lightbulb)
                        .size(icon::SM)
                        .text_color(p.info),
                )
                .child(
                    div()
                        .text_ui()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(format!("In plain words: {}", note.e.title)),
                ),
        )
        .child(
            div()
                .text_ui()
                .text_color(p.text)
                .child(StyledText::new(body).with_highlights(hl)),
        );
    if let Some(f) = &note.preview {
        card = card
            .child(
                div()
                    .text_small()
                    .text_color(p.text_muted)
                    .child(format!("Show me: {}", f.label)),
            )
            .child(code(format!("# now\n{}\n# fixed\n{}", f.before, f.after)));
    } else if let Some(example) = note.e.example {
        card = card.child(code(example.trim_end().to_owned()));
    }
    let mut links = div().flex().flex_wrap().gap(space::S3).text_small();
    for (i, l) in note.e.docs.iter().enumerate() {
        let url = l.url;
        links = links.child(
            div()
                .id(("note-link", ix * 100 + i))
                .role(Role::Link)
                .aria_label(SharedString::new_static(l.label))
                .text_color(p.link)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(l.label)
                .on_click(move |_, _, cx| cx.open_url(url))
                .test_support(),
        );
    }
    card.child(links)
}

/// A fix shown before it is applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Preview {
    /// The reported line, trimmed.
    pub before: String,
    /// The line after the fix, trimmed.
    pub after: String,
    /// What the fix does ("Use String.upcase").
    pub label: String,
}

/// The explanation's first fix that applies to `line`, previewed.
pub(crate) fn preview(e: &Explanation, line: Option<&str>) -> Option<Preview> {
    let line = line?;
    e.fixes.iter().find_map(|f| {
        Some(Preview {
            after: f.apply(line)?.trim().to_owned(),
            before: line.trim().to_owned(),
            label: f.label.clone(),
        })
    })
}

/// The popover text: the message as reported, a rule, then the explanation: title, the
/// paragraph, the fix (before and after, and how to apply it) or the example, and the
/// links. `apply_keys` is the Apply Suggested Fix shortcut as this OS writes it ("" when
/// it has none).
pub(crate) fn popover_markdown(
    message: &str,
    e: &Explanation,
    line: Option<&str>,
    apply_keys: &str,
) -> String {
    let mut md = String::with_capacity(message.len() + e.body.len() + 256);
    md.push_str(message.trim_end());
    md.push_str("\n\n---\n\n**In plain words: ");
    md.push_str(&e.title);
    md.push_str("**\n\n");
    md.push_str(&e.body);
    md.push_str("\n\n");
    if let Some(Preview {
        before,
        after,
        label,
    }) = preview(e, line)
    {
        md.push_str("**Show me:** ");
        md.push_str(&label);
        if apply_keys.is_empty() {
            md.push_str(" (Apply Suggested Fix in the Command Palette)");
        } else {
            md.push_str(&format!(" (press {apply_keys})"));
        }
        md.push_str("\n\n```elixir\n# now\n");
        md.push_str(&before);
        md.push_str("\n# fixed\n");
        md.push_str(&after);
        md.push_str("\n```\n\n");
    } else if let Some(example) = e.example {
        md.push_str("```elixir\n");
        md.push_str(example.trim_end());
        md.push_str("\n```\n\n");
    }
    let links: Vec<String> = e
        .docs
        .iter()
        .map(|l| format!("[{}]({})", l.label, l.url))
        .collect();
    md.push_str(&links.join(" · "));
    md
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_spans_lose_their_backticks() {
        let (text, spans) = code_spans("Use `^x` to compare with `x`.");
        assert_eq!(text, "Use ^x to compare with x.");
        assert_eq!(
            spans.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(),
            ["^x", "x"]
        );
    }

    const UNDEFINED: &str = "String.upcse/1 is undefined or private. Did you mean:\n\n      * upcase/1\n      * upcase/2\n";

    #[test]
    fn the_popover_shows_the_message_then_the_fix_and_links() {
        let e = explain(&Report::Diagnostic { message: UNDEFINED }).expect("explained");
        let md = popover_markdown(UNDEFINED, &e, Some("    String.upcse(name)"), "Alt+Enter");
        assert!(
            md.starts_with("String.upcse/1 is undefined or private."),
            "{md}"
        );
        assert!(md.contains("**In plain words: "), "{md}");
        assert!(
            md.contains("# now\nString.upcse(name)\n# fixed\nString.upcase(name)"),
            "{md}"
        );
        assert!(md.contains("(press Alt+Enter)"), "{md}");
        assert!(md.contains("](https://hexdocs.pm/"), "{md}");
    }

    #[test]
    fn without_a_line_the_fix_is_not_offered() {
        let e = explain(&Report::Diagnostic { message: UNDEFINED }).expect("explained");
        assert_eq!(preview(&e, None), None);
        assert_eq!(preview(&e, Some("x = 1")), None);
        let md = popover_markdown(UNDEFINED, &e, Some("x = 1"), "Alt+Enter");
        assert!(!md.contains("Show me"), "{md}");
    }

    #[test]
    fn an_example_stands_in_when_there_is_no_fix() {
        let m = "missing terminator: end (for \"do\" starting at line 1)";
        let e = explain(&Report::Diagnostic { message: m }).expect("explained");
        let md = popover_markdown(m, &e, None, "");
        if e.example.is_some() {
            assert!(md.contains("```elixir\n"), "{md}");
        }
        assert!(!md.contains("Show me"), "{md}");
    }
}
