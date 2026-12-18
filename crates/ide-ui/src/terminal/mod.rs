//! Terminals in the window (ticket C-06; ADRs 0410–0415): one [`TerminalView`] per
//! session, used by the TERMINAL panel's tabs (shells and run configurations,
//! [`panel`]) and by the CONSOLE's IEx run.
//!
//! The view owns no process. It draws its [`Session`]'s screen with [`element`], encodes
//! keys, pastes, mouse and focus events for the program ([`ide_term::keys`]), keeps the
//! selection (drag, double click for words, triple for lines, Alt for a block), copies
//! and pastes, scrolls the history with the wheel (or reports the wheel to full-screen
//! programs), and opens `path:line` links with Ctrl+click (Cmd+click on macOS) through
//! [`ide_term::links`]. The session's reader thread wakes it through a bounded(1) channel:
//! nothing runs while the program is quiet.

pub mod element;
pub mod panel;
pub mod run_ui;

use crate::design::{TypeScale as _, radius};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_term::emu::{SelectKind, Size as TermSize};
use ide_term::keys::{self, Button, Mods, MouseAction};
use ide_term::links::{self, Roots, Target};
use ide_term::session::{Session, Wake};

use element::{OnResize, TermColors, TermElement, TermGrid};

/// A wake-up for a session's reader thread and the receiver the view listens on.
pub fn wake_pair() -> (Wake, async_channel::Receiver<()>) {
    let (tx, rx) = async_channel::bounded::<()>(1);
    (
        Arc::new(move || {
            let _ = tx.try_send(());
        }),
        rx,
    )
}

/// What a terminal view tells its owner.
pub enum TerminalEvent {
    /// Open this file at this line (a link was Ctrl/Cmd+clicked).
    Open(Target),
    /// The program set its title (OSC 0/2).
    Title(SharedString),
    /// The PTY closed (the program exited).
    Ended,
    /// A message for the status bar.
    Notice(SharedString),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Drag {
    Select,
    Report(Button),
}

/// See the module docs.
pub struct TerminalView {
    session: Arc<Session>,
    grid: Rc<RefCell<TermGrid>>,
    focus: FocusHandle,
    on_resize: OnResize,
    roots: Option<Arc<Roots>>,
    drag: Option<Drag>,
    moved: bool,
    scroll_px: f32,
    was_focused: bool,
    ended: bool,
    _wake: Task<()>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

/// The platform's "command" modifier for terminal shortcuts and link clicks: Cmd on
/// macOS, Ctrl elsewhere (with Shift for copy and paste).
fn link_modifier(m: &Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        m.platform
    } else {
        m.control
    }
}

fn mods(m: &Modifiers) -> Mods {
    Mods {
        ctrl: m.control,
        alt: m.alt,
        shift: m.shift,
        platform: m.platform,
    }
}

impl TerminalView {
    /// A view of `session`, woken by `wake`; `on_resize` resizes the session's screen and
    /// PTY when the view's grid changes.
    pub fn new(
        session: Arc<Session>,
        wake: async_channel::Receiver<()>,
        on_resize: OnResize,
        cx: &mut Context<Self>,
    ) -> Self {
        let task = cx.spawn(async move |this, cx| {
            while wake.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.woken(cx)).is_err() {
                    break;
                }
            }
            this.update(cx, |this, cx| this.woken(cx)).ok();
        });
        TerminalView {
            session,
            grid: Rc::new(RefCell::new(TermGrid::default())),
            focus: cx.focus_handle(),
            on_resize,
            roots: None,
            drag: None,
            moved: false,
            scroll_px: 0.,
            was_focused: false,
            ended: false,
            _wake: task,
        }
    }

    /// Where `path:line` links are looked up.
    pub fn set_roots(&mut self, roots: Arc<Roots>) {
        self.roots = Some(roots);
    }

    /// The session.
    pub fn session(&self) -> &Arc<Session> {
        &self.session
    }

    /// Focus for typing.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Prepaint totals (perf driver); `reset` starts over.
    pub fn frame_stats(&self, reset: bool) -> element::FrameStats {
        let mut g = self.grid.borrow_mut();
        if reset {
            std::mem::take(&mut g.stats)
        } else {
            g.stats.clone()
        }
    }

    fn woken(&mut self, cx: &mut Context<Self>) {
        let (title, clip) = {
            let mut e = self.session.emu().lock();
            (e.take_title(), e.take_clipboard())
        };
        if let Some(t) = title {
            cx.emit(TerminalEvent::Title(t.unwrap_or_default().into()));
        }
        if let Some(c) = clip {
            cx.write_to_clipboard(ClipboardItem::new_string(c));
        }
        if self.session.ended() && !self.ended {
            self.ended = true;
            cx.emit(TerminalEvent::Ended);
        }
        cx.notify();
    }

    /// Writes `text` to the screen (not to the program): exit banners.
    pub fn print(&mut self, text: &[u8], cx: &mut Context<Self>) {
        self.session.emu().lock().feed(text);
        cx.notify();
    }

    fn send(&self, bytes: Vec<u8>) {
        if !self.ended {
            self.session.send(bytes);
        }
    }

    /// Copies the selection; true if there was one.
    pub fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.session.emu().lock().selection_text();
        match text {
            Some(t) => {
                cx.write_to_clipboard(ClipboardItem::new_string(t));
                true
            }
            None => false,
        }
    }

    /// Pastes the clipboard's text (bracketed when the program asked for it).
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        let bracketed = {
            let mut e = self.session.emu().lock();
            e.scroll_to_bottom();
            e.select_clear();
            e.modes().bracketed_paste
        };
        self.send(keys::paste_bytes(&text, bracketed));
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        let mac = cfg!(target_os = "macos");
        let key = k.key.as_str();
        let shortcut = if mac {
            m.platform && !m.control
        } else {
            m.control && m.shift
        };
        if shortcut {
            let done = match key {
                "c" => {
                    self.copy(cx);
                    true
                }
                "v" => {
                    self.paste(cx);
                    true
                }
                "a" => {
                    self.session.emu().lock().select_all();
                    true
                }
                _ => false,
            };
            if done {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        // Workspace shortcuts pass through (not sent to the program): Ctrl+` (show and new
        // terminal) and, off macOS, Ctrl+Shift+<key> (palette, find in project…), which
        // programs cannot tell from Ctrl+<key> anyway.
        if m.control && (key == "`" || (!mac && m.shift && key.chars().count() == 1)) {
            return;
        }
        if m.shift && key == "insert" {
            self.paste(cx);
            cx.stop_propagation();
            return;
        }
        // History: Shift+PageUp/PageDown/Home/End (not sent to the program).
        if m.shift && !m.control && !m.alt {
            let mut e = self.session.emu().lock();
            let handled = match key {
                "pageup" => {
                    e.scroll_page(true);
                    true
                }
                "pagedown" => {
                    e.scroll_page(false);
                    true
                }
                "home" if !e.modes().alt_screen => {
                    e.scroll_to_top();
                    true
                }
                "end" if !e.modes().alt_screen => {
                    e.scroll_to_bottom();
                    true
                }
                _ => false,
            };
            drop(e);
            if handled {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        let app_cursor = self.session.emu().lock().modes().app_cursor;
        if let Some(bytes) = keys::encode_key(key, k.key_char.as_deref(), mods(m), app_cursor) {
            {
                let mut e = self.session.emu().lock();
                e.scroll_to_bottom();
                e.select_clear();
            }
            self.send(bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn cell(&self, p: Point<Pixels>) -> Option<(u16, u16, bool)> {
        self.grid.borrow().cell_at(p)
    }

    /// The link at viewport cell `(row, col)`: its row text and the link.
    fn link_at(&self, row: u16, col: u16) -> Option<(String, links::Link, u16, u16)> {
        let g = self.grid.borrow();
        let r = g.row(row)?;
        let byte = r.col_to_byte(col);
        let mut found = Vec::new();
        links::find(&r.text, &mut found);
        let l = found
            .into_iter()
            .find(|l| l.span.start <= byte && byte < l.span.end)?;
        let (a, b) = (r.byte_to_col(l.span.start), r.byte_to_col(l.span.end));
        Some((r.text.clone(), l, a, b.saturating_sub(a)))
    }

    fn open_link(&mut self, row: u16, col: u16, cx: &mut Context<Self>) -> bool {
        let Some((text, link, _, _)) = self.link_at(row, col) else {
            return false;
        };
        let Some(roots) = self.roots.clone() else {
            cx.emit(TerminalEvent::Notice("Links need an open folder".into()));
            return true;
        };
        let task =
            cx.background_spawn(
                async move { links::resolve(&text, &link, &roots, &|p| p.is_file()) },
            );
        cx.spawn(async move |this, cx| {
            let t = task.await;
            this.update(cx, |_, cx| match t {
                Some(t) => cx.emit(TerminalEvent::Open(t)),
                None => cx.emit(TerminalEvent::Notice(
                    "No such file in the project, its dependencies or the toolchain".into(),
                )),
            })
            .ok();
        })
        .detach();
        true
    }

    fn report(
        &self,
        button: Button,
        action: MouseAction,
        row: u16,
        col: u16,
        m: &Modifiers,
    ) -> bool {
        let modes = self.session.emu().lock().modes();
        if !modes.mouse() || m.shift {
            return false;
        }
        if let Some(b) = keys::mouse_report(button, action, row, col, mods(m), &modes) {
            self.send(b);
        }
        true
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus.clone(), cx);
        let Some((row, col, right)) = self.cell(ev.position) else {
            return;
        };
        let button = match ev.button {
            MouseButton::Left => Button::Left,
            MouseButton::Middle => Button::Middle,
            MouseButton::Right => Button::Right,
            _ => return,
        };
        if button == Button::Left && link_modifier(&ev.modifiers) && self.open_link(row, col, cx) {
            return;
        }
        if self.report(button, MouseAction::Press, row, col, &ev.modifiers) {
            self.drag = Some(Drag::Report(button));
            return;
        }
        if button != Button::Left {
            return;
        }
        let kind = match ev.click_count {
            2 => SelectKind::Word,
            3.. => SelectKind::Line,
            _ if ev.modifiers.alt => SelectKind::Block,
            _ => SelectKind::Simple,
        };
        self.session
            .emu()
            .lock()
            .select_start(row, col, right, kind);
        self.drag = Some(Drag::Select);
        self.moved = ev.click_count > 1;
        cx.notify();
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((row, col, right)) = self.cell(ev.position) else {
            return;
        };
        match self.drag {
            Some(Drag::Select) if ev.pressed_button == Some(MouseButton::Left) => {
                self.session.emu().lock().select_update(row, col, right);
                self.moved = true;
                cx.notify();
                return;
            }
            Some(Drag::Report(b)) if ev.pressed_button.is_some() => {
                self.report(b, MouseAction::Motion, row, col, &ev.modifiers);
                return;
            }
            _ => {}
        }
        if ev.pressed_button.is_none() {
            let modes = self.session.emu().lock().modes();
            if modes.mouse_motion {
                self.report(Button::None, MouseAction::Motion, row, col, &ev.modifiers);
            }
        }
        let hover = if link_modifier(&ev.modifiers) {
            self.link_at(row, col).map(|(_, _, a, n)| (row, a, n))
        } else {
            None
        };
        let mut g = self.grid.borrow_mut();
        if g.hover != hover {
            g.hover = hover;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, ev: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((row, col, _)) = self.cell(ev.position) else {
            return;
        };
        match self.drag.take() {
            Some(Drag::Report(b)) => {
                self.report(b, MouseAction::Release, row, col, &ev.modifiers);
            }
            Some(Drag::Select) if !self.moved => {
                self.session.emu().lock().select_clear();
                cx.notify();
            }
            _ => {}
        }
    }

    fn scroll(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let lh = self
            .grid
            .borrow()
            .metrics
            .map_or(17., |m| f32::from(m.line_h));
        self.scroll_px += f32::from(ev.delta.pixel_delta(px(lh)).y);
        let lines = (self.scroll_px / lh).trunc() as i32;
        if lines == 0 {
            return;
        }
        self.scroll_px -= lines as f32 * lh;
        let modes = self.session.emu().lock().modes();
        if modes.mouse() && !ev.modifiers.shift {
            if let Some((row, col, _)) = self.cell(ev.position) {
                let b = if lines > 0 {
                    Button::WheelUp
                } else {
                    Button::WheelDown
                };
                for _ in 0..lines.unsigned_abs().min(10) {
                    self.report(b, MouseAction::Press, row, col, &ev.modifiers);
                }
            }
            return;
        }
        if let Some(bytes) = keys::wheel_keys(lines, &modes) {
            self.send(bytes);
            return;
        }
        self.session.emu().lock().scroll(lines);
        cx.notify();
    }

    fn colors(cx: &App) -> TermColors {
        let t = cx.theme();
        TermColors {
            fg: t.foreground,
            bg: t.background,
            cursor: t.caret,
            selection: t.selection,
            link: t.link,
            dark: t.is_dark(),
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        if focused != self.was_focused {
            self.was_focused = focused;
            let modes = self.session.emu().lock().modes();
            if let Some(b) = keys::focus_report(focused, &modes) {
                self.send(b.to_vec());
            }
        }
        let theme = cx.theme();
        let (muted, warn, bg) = (theme.muted_foreground, theme.warning, theme.background);
        let family = theme.mono_font_family.clone();
        let colors = Self::colors(cx);
        let (offset, history, truncated, scrollback) = {
            let g = self.grid.borrow();
            (
                g.frame.display_offset,
                g.frame.history,
                g.frame.truncated(),
                g.frame.scrollback,
            )
        };
        let badge: Option<SharedString> = if offset > 0 {
            let mut s = format!("↑ {offset} of {history} lines");
            if truncated && offset >= history {
                s.push_str(&format!(
                    " · older output dropped (the history keeps {scrollback} lines)"
                ));
            }
            s.push_str(" · Shift+End: live");
            Some(s.into())
        } else {
            None
        };
        let elem = TermElement::new(
            self.session.emu().clone(),
            self.grid.clone(),
            colors,
            family,
            focused,
            self.on_resize.clone(),
        );
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(bg)
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(elem)
            .when_some(badge, |d, b| {
                d.child(
                    div()
                        .absolute()
                        .top_1()
                        .right_2()
                        .px_2()
                        .rounded(radius::SM)
                        .bg(bg)
                        .border_1()
                        .border_color(muted)
                        .text_small()
                        .text_color(if truncated { warn } else { muted })
                        .child(b),
                )
            })
    }
}

/// Resizes `session`'s screen to `size` (the PTY is resized by the caller's closure).
pub fn resize_screen(session: &Session, size: TermSize) {
    session.emu().lock().resize(size);
}

/// `text` with its `path:line` stack-frame links underlined in `link` and clickable (pipe
/// output: the CONSOLE's log, the RUN dock; ADR 0413). `on_click` gets the text and the
/// link; resolving it against the project is the caller's (off the UI thread). Lines
/// without a `:digit` pay one byte scan.
pub fn linked_text(
    id: impl Into<ElementId>,
    text: SharedString,
    link: Hsla,
    on_click: impl Fn(String, links::Link, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let mut found = Vec::new();
    links::find(&text, &mut found);
    if found.is_empty() {
        return StyledText::new(text).into_any_element();
    }
    let style = HighlightStyle {
        color: Some(link),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            color: Some(link),
            wavy: false,
        }),
        ..HighlightStyle::default()
    };
    let highlights = found
        .iter()
        .map(|l| (l.span.clone(), style))
        .collect::<Vec<_>>();
    let ranges = found.iter().map(|l| l.span.clone()).collect();
    let owned = text.to_string();
    InteractiveText::new(id, StyledText::new(text).with_highlights(highlights))
        .on_click(ranges, move |i, window, cx| {
            if let Some(l) = found.get(i) {
                on_click(owned.clone(), l.clone(), window, cx);
            }
        })
        .into_any_element()
}
