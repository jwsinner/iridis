//! The CONSOLE tab of the bottom panel (E-01 GUI; ADRs 0341, 0342): the running app's
//! output, or its IEx terminal.
//!
//! Pipe output is a [`LogBuf`](super::log::LogBuf) drawn by a `uniform_list` (only the
//! visible lines are laid out; it follows the end unless the user scrolled up). An IEx run
//! is a [`Term`](super::term::Term): the visible screen is copied under its lock and drawn
//! as styled rows; keystrokes are encoded and queued to the PTY's writer thread; the cell
//! grid follows the panel's size (the PTY is resized with it). The reader threads wake
//! this view through a bounded(1) channel, so nothing runs while the app is quiet.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::term::{self, Color, Line, Mods};
use super::{ConsoleData, RuntimeEvent, RuntimeService, lock};

const LINE_H: f32 = 17.;
const FONT: f32 = 12.;

/// What the console asks the workspace for.
pub enum ConsoleEvent {
    /// Show the runtime workspace.
    ShowRuntime,
}

/// See the module docs.
pub struct ConsoleView {
    service: Entity<RuntimeService>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    follow: bool,
    rows: Vec<Line>,
    /// The terminal area as last laid out.
    area: Rc<Cell<Bounds<Pixels>>>,
    cell_w: Option<Pixels>,
    wake: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ConsoleEvent> for ConsoleView {}

impl ConsoleView {
    pub fn new(service: Entity<RuntimeService>, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            cx.observe(&service, |_, _, cx| cx.notify()),
            cx.subscribe(&service, |this, _, ev: &RuntimeEvent, cx| {
                if let RuntimeEvent::Started = ev {
                    this.follow = true;
                    this.listen(cx);
                }
            }),
        ];
        Self {
            service,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            follow: true,
            rows: Vec::new(),
            area: Rc::new(Cell::new(Bounds::default())),
            cell_w: None,
            wake: None,
            _subs: subs,
        }
    }

    /// Focus for typing into IEx.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    fn listen(&mut self, cx: &mut Context<Self>) {
        let Some(rx) = self.service.read(cx).slot.as_ref().map(|s| s.wake()) else {
            return;
        };
        self.wake = Some(cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if this.follow {
                            this.scroll_to_end(cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        if let Some(ConsoleData::Log(buf)) = self.console(cx) {
            let n = lock(&buf).len();
            if n > 0 {
                self.scroll.scroll_to_item(n, ScrollStrategy::Top);
            }
        }
    }

    fn console(&self, cx: &App) -> Option<ConsoleData> {
        self.service
            .read(cx)
            .slot
            .as_ref()
            .map(|s| s.console.clone())
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ConsoleData::Term { term, input }) = self.console(cx) else {
            return;
        };
        let k = &ev.keystroke;
        let m = Mods {
            ctrl: k.modifiers.control,
            alt: k.modifiers.alt,
            shift: k.modifiers.shift,
            platform: k.modifiers.platform,
        };
        // Paste: Ctrl+Shift+V (Cmd+V on macOS).
        let paste = (m.ctrl && m.shift && k.key == "v") || (m.platform && k.key == "v");
        if paste {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                let bracketed = lock(&term).bracketed_paste();
                let _ = input.send(term::paste_bytes(&text, bracketed));
            }
            cx.stop_propagation();
            return;
        }
        let mut t = lock(&term);
        let app_cursor = t.application_cursor();
        if let Some(bytes) = term::encode_key(&k.key, k.key_char.as_deref(), m, app_cursor) {
            t.scroll_to_live();
            drop(t);
            let _ = input.send(bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn render_log_lines(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(ConsoleData::Log(buf)) = self.console(cx) else {
            return Vec::new();
        };
        let theme = cx.theme();
        let (fg, warn) = (theme.foreground, theme.warning);
        let mono = theme.mono_font_family.clone();
        let b = lock(&buf);
        let extra = usize::from(b.dropped_lines() > 0);
        range
            .map(|i| {
                let (text, color): (SharedString, Hsla) = if extra == 1 && i == 0 {
                    (
                        format!("[… {} earlier lines dropped …]", b.dropped_lines()).into(),
                        warn,
                    )
                } else {
                    (b.line(i - extra).to_owned().into(), fg)
                };
                div()
                    .h(px(LINE_H))
                    .px_2()
                    .font_family(mono.clone())
                    .text_size(px(FONT))
                    .whitespace_nowrap()
                    .text_color(color)
                    .child(text)
                    .into_any_element()
            })
            .collect()
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let svc = self.service.read(cx);
        let theme = cx.theme();
        let (muted, fg, border, hover) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.list_hover,
        );
        let Some(slot) = svc.slot.as_ref() else {
            return div().into_any_element();
        };
        let state = super::view::state_label(slot);
        let alive = slot.alive() && slot.busy.is_none();
        let svc_entity = self.service.clone();
        let svc2 = self.service.clone();
        div()
            .h(px(26.))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .border_b_1()
            .border_color(border)
            .text_xs()
            .child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(fg)
                    .child(SharedString::from(format!("$ {}", slot.command))),
            )
            .child(div().text_color(muted).child(state))
            .child(div().flex_1())
            .child(super::view::button(
                "console-runtime",
                "Runtime",
                true,
                hover,
                border,
                cx.listener(|_, _, _, cx| cx.emit(ConsoleEvent::ShowRuntime)),
            ))
            .when(slot.attached(), |d| {
                d.child(super::view::button(
                    "console-detach",
                    "Detach",
                    true,
                    hover,
                    border,
                    move |_, _, cx| svc2.update(cx, |s, cx| s.detach(cx)),
                ))
            })
            .child(super::view::button(
                "console-stop",
                "Stop",
                alive,
                hover,
                border,
                move |_, _, cx| svc_entity.update(cx, |s, cx| s.stop(cx)),
            ))
            .into_any_element()
    }

    fn terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(ConsoleData::Term { term, .. }) = self.console(cx) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let mono = theme.mono_font_family.clone();
        let (fg, bg) = (theme.foreground, theme.background);
        let dark = theme.is_dark();
        let cell_w = *self.cell_w.get_or_insert_with(|| {
            let id = window.text_system().resolve_font(&font(mono.clone()));
            window
                .text_system()
                .ch_width(id, px(FONT))
                .unwrap_or(px(FONT * 0.6))
        });
        let focused = self.focus.is_focused(window);
        lock(&term).visible(focused, &mut self.rows);
        let lines: Vec<AnyElement> = self
            .rows
            .iter()
            .map(|l| {
                let hl = l
                    .runs
                    .iter()
                    .map(|(r, s)| (r.clone(), highlight(s, fg, bg, dark)))
                    .collect::<Vec<_>>();
                div()
                    .h(px(LINE_H))
                    .whitespace_nowrap()
                    .child(StyledText::new(SharedString::from(l.text.clone())).with_highlights(hl))
                    .into_any_element()
            })
            .collect();
        let area = self.area.clone();
        let svc = self.service.clone();
        let term_scroll = term.clone();
        div()
            .id("console-terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .px_2()
            .font_family(mono)
            .text_size(px(FONT))
            .text_color(fg)
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus.clone(), cx);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                let dy = ev.delta.pixel_delta(px(LINE_H)).y;
                let rows = (f32::from(dy) / LINE_H).round() as i32;
                if rows != 0 {
                    lock(&term_scroll).scroll(rows);
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        if area.get() != bounds {
                            area.set(bounds);
                            let cols = (f32::from(bounds.size.width) / f32::from(cell_w)).floor();
                            let rows = (f32::from(bounds.size.height) / LINE_H).floor();
                            svc.update(cx, |s, _| {
                                s.resize_term(rows.max(2.) as u16, cols.max(10.) as u16)
                            });
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(lines)
            .into_any_element()
    }
}

/// xterm's 16 colours, a little softened for the dark theme.
fn ansi(i: u8, dark: bool) -> Hsla {
    const DARK: [u32; 16] = [
        0x1e1e1e, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xd0d0d0, 0x7f848e,
        0xff7a85, 0xb5e890, 0xffd68a, 0x82c4ff, 0xde9bf0, 0x7fd8e3, 0xffffff,
    ];
    const LIGHT: [u32; 16] = [
        0x000000, 0xc0392b, 0x2e7d32, 0x9a6700, 0x1f5fbf, 0x8e3fa8, 0x0f7c86, 0x6e6e6e, 0x555555,
        0xe53935, 0x388e3c, 0xb7791f, 0x1e88e5, 0xab47bc, 0x00838f, 0x111111,
    ];
    let table = if dark { &DARK } else { &LIGHT };
    let v = match i {
        0..=15 => table[i as usize],
        16..=231 => {
            let n = i - 16;
            let c = |x: u8| if x == 0 { 0 } else { 55 + 40 * x as u32 };
            (c(n / 36) << 16) | (c((n / 6) % 6) << 8) | c(n % 6)
        }
        _ => {
            let g = 8 + 10 * (i - 232) as u32;
            (g << 16) | (g << 8) | g
        }
    };
    rgb(v).into()
}

fn color(c: Color, dark: bool) -> Option<Hsla> {
    match c {
        Color::Default => None,
        Color::Idx(i) => Some(ansi(i, dark)),
        Color::Rgb(r, g, b) => Some(rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into()),
    }
}

fn highlight(s: &term::Style, fg: Hsla, bg: Hsla, dark: bool) -> HighlightStyle {
    let (mut f, mut b) = (color(s.fg, dark), color(s.bg, dark));
    if s.inverse {
        let nf = b.unwrap_or(bg);
        let nb = f.unwrap_or(fg);
        f = Some(nf);
        b = Some(nb);
    }
    HighlightStyle {
        color: f,
        background_color: b,
        font_weight: s.bold.then_some(FontWeight::BOLD),
        font_style: s.italic.then_some(FontStyle::Italic),
        underline: s.underline.then(|| UnderlineStyle {
            thickness: px(1.),
            color: f,
            wavy: false,
        }),
        ..HighlightStyle::default()
    }
}

impl Render for ConsoleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let svc = self.service.read(cx);
        let starting = svc.starting;
        let Some(console) = svc.slot.as_ref().map(|s| s.console.clone()) else {
            let text = match starting {
                Some(k) => format!("Starting ({})…", k.label()),
                None => "Nothing is running. Start the app with Run, Run Plain or Run in IEx \
                         (command palette, or the RUNTIME view)."
                    .to_owned(),
            };
            return div()
                .size_full()
                .p_3()
                .text_xs()
                .text_color(muted)
                .child(text)
                .into_any_element();
        };
        let header = self.header(cx);
        let body = match console {
            ConsoleData::Log(buf) => {
                let b = lock(&buf);
                let count = b.len() + usize::from(b.dropped_lines() > 0);
                drop(b);
                if count == 0 {
                    div()
                        .p_3()
                        .text_xs()
                        .text_color(muted)
                        .child("No output yet.")
                        .into_any_element()
                } else {
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            uniform_list(
                                "console-lines",
                                count,
                                cx.processor(Self::render_log_lines),
                            )
                            .size_full()
                            .track_scroll(&self.scroll),
                        )
                        .vertical_scrollbar(&self.scroll)
                        .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                            this.follow = this.scroll.is_scrolled_to_end().unwrap_or(true);
                            cx.notify();
                        }))
                        .into_any_element()
                }
            }
            ConsoleData::Term { .. } => self.terminal(window, cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn colours_cover_the_256_palette() {
        assert_ne!(ansi(1, true), ansi(2, true));
        let _ = ansi(200, false);
        let _ = ansi(250, true);
        assert_eq!(color(Color::Default, true), None);
        let s = term::Style {
            inverse: true,
            ..term::Style::default()
        };
        let fg: Hsla = rgb(0xffffff).into();
        let bg: Hsla = rgb(0x000000).into();
        let h = highlight(&s, fg, bg, true);
        assert_eq!(h.color, Some(bg));
        assert_eq!(h.background_color, Some(fg));
    }
}
