//! Editor area: tabs over gpui-component `EditorState`s, open/save/close with conflict checks.
//!
//! Buffer ownership (ADR 0031): for the demo each tab's `EditorState` owns its rope. Files are
//! read and written through `ide_fs`, whose `FileStamp` makes every save refuse to overwrite a
//! file changed on disk; the user then chooses Overwrite, Reload or Cancel. `ide-doc` becomes the
//! canonical store in B-01/B-02.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use gpui_kit::component::input::{Editor, EditorState, InputEvent, Position};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_fs::{FileStamp, WriteError};

use crate::languages::{self, Lang};

/// One open file.
pub struct Tab {
    /// Absolute path.
    pub path: PathBuf,
    /// File name.
    pub title: SharedString,
    /// Path shown in the status bar (project-relative when possible).
    pub display_path: SharedString,
    /// Editor language.
    pub lang: Lang,
    /// The editor.
    pub state: Entity<EditorState>,
    /// Unsaved changes.
    pub dirty: bool,
    /// Incremented on every edit.
    version: u64,
    /// What the file looked like on disk when last read or saved.
    stamp: Option<FileStamp>,
    /// Opened lossily (not UTF-8): saving is disabled.
    pub read_only: bool,
    _sub: Subscription,
}

/// Events for the workspace.
pub enum EditorsEvent {
    /// Active tab changed (or its file was replaced); status bar and window title follow.
    ActiveChanged,
    /// A tab's dirty state changed.
    DirtyChanged,
    /// A transient message for the status bar.
    Notice(SharedString),
    /// A file was written (with the text that was saved).
    Saved(PathBuf, SharedString),
    /// The active file of a [`Editors::restore`] is open, active and focused (asynchronous
    /// restores only). Carries its path and text.
    RestoredActive(PathBuf, SharedString),
    /// The frame showing the restored active file has been drawn: `ttw.s1`'s "last file
    /// visible and editable".
    RestoredDrawn,
}

/// The tabbed editor area.
pub struct Editors {
    tabs: Vec<Tab>,
    active: Option<usize>,
    root: Option<PathBuf>,
    /// The restored active tab was inserted and its frame not yet drawn (see `render`).
    restore_draw_pending: bool,
}

impl EventEmitter<EditorsEvent> for Editors {}

impl Editors {
    /// No tabs.
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            root: None,
            restore_draw_pending: false,
        }
    }

    /// Set the project root (for display paths).
    pub fn set_root(&mut self, root: Option<PathBuf>) {
        self.root = root;
    }

    /// The active tab.
    pub fn active(&self) -> Option<&Tab> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    /// Number of tabs with unsaved changes.
    pub fn dirty_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.dirty).count()
    }

    /// Whether there are no tabs.
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    fn display_path(&self, path: &Path) -> SharedString {
        let rel = self
            .root
            .as_deref()
            .and_then(|r| path.strip_prefix(r).ok())
            .unwrap_or(path);
        SharedString::from(rel.to_string_lossy().replace('\\', "/"))
    }

    /// Open `path` (or switch to it) and optionally put the cursor on `line` (0-based).
    pub fn open(
        &mut self,
        path: PathBuf,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.tabs.iter().position(|t| t.path == path) {
            self.activate(ix, window, cx);
            if let Some(line) = line {
                self.goto_line(line, window, cx);
            }
            return;
        }
        let read_path = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ide_fs::read_text(&read_path) })
                .await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(read) => {
                    this.insert_tab(path, read, line, true, window, cx);
                }
                Err(e) => {
                    log::warn!("open {path:?}: {e}");
                    cx.emit(EditorsEvent::Notice(
                        format!("Could not open {}: {e}", path.display()).into(),
                    ));
                }
            })
            .ok();
        })
        .detach();
    }

    /// Restore tabs from the session (or the command line): `active` (one of `paths`) is
    /// opened and focused first, so `ttw.s1` doesn't wait for the others; then the rest are
    /// read in one background task and inserted around it in `paths` order, without changing
    /// the active tab. Unreadable files are skipped (logged).
    ///
    /// `prefetched` is the active file's read started in `main()`. If it has already finished
    /// the tab is inserted now and its path and text are returned (the caller is the
    /// workspace, mid-construction, so no event is sent); otherwise
    /// [`EditorsEvent::RestoredActive`] follows once it is open.
    pub fn restore(
        &mut self,
        paths: Vec<PathBuf>,
        active: Option<PathBuf>,
        prefetched: Option<Receiver<std::io::Result<ide_fs::ReadText>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(PathBuf, SharedString)> {
        let active = active.or_else(|| paths.last().cloned())?;
        let mut pending = prefetched;
        let mut done = None;
        if let Some(rx) = &pending {
            match rx.try_recv() {
                Ok(Ok(read)) => {
                    let text = SharedString::from(read.text.clone());
                    self.insert_tab(active.clone(), read, None, true, window, cx);
                    self.restore_draw_pending = true;
                    done = Some((active.clone(), text));
                    pending = None;
                }
                Ok(Err(e)) => {
                    log::warn!("restore {active:?}: {e}");
                    self.restore_draw_pending = true;
                    done = Some((active.clone(), SharedString::new_static("")));
                    pending = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => pending = None,
            }
        }
        let first_done = done.is_some();
        let order = paths.clone();
        cx.spawn_in(window, async move |this, cx| {
            if !first_done {
                let first = active.clone();
                let read = cx
                    .background_executor()
                    .spawn(async move {
                        match pending.and_then(|rx| rx.recv().ok()) {
                            Some(r) => r,
                            None => ide_fs::read_text(&first),
                        }
                    })
                    .await;
                this.update_in(cx, |this, window, cx| match read {
                    Ok(read) => {
                        let text = SharedString::from(read.text.clone());
                        this.insert_tab(active.clone(), read, None, true, window, cx);
                        this.restore_draw_pending = true;
                        cx.emit(EditorsEvent::RestoredActive(active.clone(), text));
                    }
                    Err(e) => {
                        log::warn!("restore {active:?}: {e}");
                        this.restore_draw_pending = true;
                        cx.notify();
                        cx.emit(EditorsEvent::RestoredActive(
                            active.clone(),
                            SharedString::new_static(""),
                        ));
                    }
                })
                .ok();
            }
            let rest: Vec<PathBuf> = paths.into_iter().filter(|p| *p != active).collect();
            if rest.is_empty() {
                return;
            }
            let reads = cx
                .background_executor()
                .spawn(async move {
                    rest.into_iter()
                        .map(|p| {
                            let r = ide_fs::read_text(&p);
                            (p, r)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                for (p, r) in reads {
                    match r {
                        Ok(read) => this.insert_tab(p, read, None, false, window, cx),
                        Err(e) => log::warn!("restore {p:?}: {e}"),
                    }
                }
                this.reorder(&order);
                cx.emit(EditorsEvent::ActiveChanged);
                cx.notify();
            })
            .ok();
        })
        .detach();
        done
    }

    /// Sort tabs into `order` (tabs not in it go last), keeping the active tab active.
    fn reorder(&mut self, order: &[PathBuf]) {
        let active = self.active.map(|a| self.tabs[a].path.clone());
        let rank = |p: &Path| order.iter().position(|o| o == p).unwrap_or(usize::MAX);
        self.tabs.sort_by_key(|t| rank(&t.path));
        self.active = active.and_then(|a| self.tabs.iter().position(|t| t.path == a));
    }

    /// Paths of the open tabs, in order, and the active one (for the session).
    pub fn session_tabs(&self) -> (Vec<PathBuf>, Option<PathBuf>) {
        (
            self.tabs.iter().map(|t| t.path.clone()).collect(),
            self.active().map(|t| t.path.clone()),
        )
    }

    fn insert_tab(
        &mut self,
        path: PathBuf,
        read: ide_fs::ReadText,
        line: Option<u32>,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A second open may have raced the first.
        if let Some(ix) = self.tabs.iter().position(|t| t.path == path) {
            if activate {
                self.activate(ix, window, cx);
            }
            return;
        }
        let lang = languages::for_path(&path);
        let text = SharedString::from(read.text);
        let state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang.id)
                .default_value(text)
        });
        if read.lossy {
            state.update(cx, |s, cx| s.set_readonly(true, cx));
            cx.emit(EditorsEvent::Notice(
                "File is not valid UTF-8: opened read-only".into(),
            ));
        }
        let sub = cx.subscribe(&state, |this, state, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev
                && let Some(tab) = this.tabs.iter_mut().find(|t| t.state == state)
            {
                tab.version += 1;
                if !tab.dirty {
                    tab.dirty = true;
                    cx.emit(EditorsEvent::DirtyChanged);
                    cx.notify();
                }
            }
        });
        let title = SharedString::from(
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        let tab = Tab {
            display_path: self.display_path(&path),
            path,
            title,
            lang,
            state,
            dirty: false,
            version: 0,
            stamp: Some(read.stamp),
            read_only: read.lossy,
            _sub: sub,
        };
        let ix = self.active.map_or(self.tabs.len(), |a| a + 1);
        self.tabs.insert(ix, tab);
        if !activate {
            // Inserted after the active tab: the active index is unchanged.
            return;
        }
        self.activate(ix, window, cx);
        if let Some(line) = line {
            self.goto_line(line, window, cx);
        }
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = Some(ix);
        if let Some(tab) = self.tabs.get(ix) {
            let state = tab.state.clone();
            state.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.emit(EditorsEvent::ActiveChanged);
        cx.notify();
    }

    /// Focus the active editor.
    pub fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if let Some(tab) = self.active() {
            let state = tab.state.clone();
            state.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    /// Move the active editor's cursor to `line` (0-based), centered.
    pub fn goto_line(&mut self, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active() {
            tab.state.update(cx, |s, cx| {
                s.set_cursor_position(Position { line, character: 0 }, window, cx);
            });
        }
    }

    /// Cycle tabs.
    pub fn cycle(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tabs.len() as isize;
        if let Some(a) = self.active
            && n > 1
        {
            let ix = (a as isize + delta).rem_euclid(n) as usize;
            self.activate(ix, window, cx);
        }
    }

    /// Save the active tab.
    pub fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active {
            self.save(ix, false, None, window, cx);
        }
    }

    /// Save tab `ix`. With `force`, overwrite even if the file changed on disk. `then_close`
    /// closes the tab after a successful save.
    fn save(
        &mut self,
        ix: usize,
        force: bool,
        then_close: Option<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(ix) else { return };
        if tab.read_only {
            cx.emit(EditorsEvent::Notice(
                "This file was opened read-only (not UTF-8)".into(),
            ));
            return;
        }
        let path = tab.path.clone();
        let text = tab.state.read(cx).value();
        let saved_text = text.clone();
        let version = tab.version;
        let expected = if force {
            ide_fs::current_stamp(&path).ok().flatten()
        } else {
            tab.stamp
        };
        let state = tab.state.clone();
        cx.spawn_in(window, async move |this, cx| {
            let write_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { ide_fs::write_text_checked(&write_path, &text, expected) })
                .await;
            match result {
                Ok(stamp) => {
                    this.update_in(cx, |this, window, cx| {
                        if let Some(ix) = this.tabs.iter().position(|t| t.state == state) {
                            let tab = &mut this.tabs[ix];
                            tab.stamp = Some(stamp);
                            tab.dirty = tab.version != version;
                            cx.emit(EditorsEvent::DirtyChanged);
                            cx.emit(EditorsEvent::Notice(format!("Saved {}", tab.title).into()));
                            cx.emit(EditorsEvent::Saved(tab.path.clone(), saved_text.clone()));
                            cx.notify();
                            if then_close.is_some() && !this.tabs[ix].dirty {
                                this.remove_tab(ix, window, cx);
                            }
                        }
                    })
                    .ok();
                }
                Err(WriteError::Conflict { current }) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let (msg, answers): (String, &[&str]) = if current.is_some() {
                        (
                            format!("{name} changed on disk since it was opened."),
                            &["Overwrite", "Reload from Disk", "Cancel"],
                        )
                    } else {
                        (
                            format!("{name} was deleted on disk."),
                            &["Save Anyway", "Cancel"],
                        )
                    };
                    let Ok(answer) = this.update_in(cx, |_, window, cx| {
                        window.prompt(
                            PromptLevel::Warning,
                            &msg,
                            Some("Your unsaved edits are still in the editor."),
                            answers,
                            cx,
                        )
                    }) else {
                        return;
                    };
                    let Ok(choice) = answer.await else { return };
                    this.update_in(cx, |this, window, cx| {
                        let Some(ix) = this.tabs.iter().position(|t| t.state == state) else {
                            return;
                        };
                        match (current.is_some(), choice) {
                            (_, 0) => this.save(ix, true, then_close, window, cx),
                            (true, 1) => this.reload(ix, window, cx),
                            _ => {}
                        }
                    })
                    .ok();
                }
                Err(WriteError::Io(e)) => {
                    log::warn!("save {path:?}: {e}");
                    let msg = format!("Could not save {}: {e}", path.display());
                    this.update_in(cx, |_, window, cx| {
                        drop(window.prompt(PromptLevel::Critical, &msg, None, &["OK"], cx));
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    /// Replace tab `ix`'s text with the file on disk (discarding edits).
    fn reload(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        match ide_fs::read_text(&tab.path) {
            Ok(read) => {
                let state = tab.state.clone();
                state.update(cx, |s, cx| {
                    s.set_value(SharedString::from(read.text), window, cx)
                });
                let tab = &mut self.tabs[ix];
                tab.stamp = Some(read.stamp);
                tab.dirty = false;
                tab.read_only = read.lossy;
                cx.emit(EditorsEvent::DirtyChanged);
                cx.notify();
            }
            Err(e) => cx.emit(EditorsEvent::Notice(
                format!("Could not reload: {e}").into(),
            )),
        }
    }

    /// Close the active tab, asking first if it has unsaved changes.
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active {
            self.close(ix, window, cx);
        }
    }

    fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        if !tab.dirty {
            self.remove_tab(ix, window, cx);
            return;
        }
        let msg = format!("Save changes to {}?", tab.title);
        let state = tab.state.clone();
        let answer = window.prompt(
            PromptLevel::Warning,
            &msg,
            Some("Your changes will be lost if you don't save them."),
            &["Save", "Don't Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = answer.await else { return };
            this.update_in(cx, |this, window, cx| {
                let Some(ix) = this.tabs.iter().position(|t| t.state == state) else {
                    return;
                };
                match choice {
                    0 => this.save(ix, false, Some(()), window, cx),
                    1 => this.remove_tab(ix, window, cx),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    fn remove_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.remove(ix);
        self.active = if self.tabs.is_empty() {
            None
        } else {
            Some(match self.active {
                Some(a) if a > ix => a - 1,
                Some(a) if a == ix => ix.min(self.tabs.len() - 1),
                Some(a) => a,
                None => 0,
            })
        };
        if let Some(a) = self.active {
            self.activate(a, window, cx);
        } else {
            cx.emit(EditorsEvent::ActiveChanged);
            cx.notify();
        }
    }

    /// Save every dirty tab synchronously (used when the window closes). Returns the names of
    /// files that could not be saved (conflicts included: nothing is overwritten).
    pub fn save_all_blocking(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let mut failed = Vec::new();
        for tab in self.tabs.iter_mut().filter(|t| t.dirty) {
            if tab.read_only {
                failed.push(tab.title.to_string());
                continue;
            }
            let text = tab.state.read(cx).value();
            match ide_fs::write_text_checked(&tab.path, &text, tab.stamp) {
                Ok(stamp) => {
                    tab.stamp = Some(stamp);
                    tab.dirty = false;
                }
                Err(e) => {
                    log::warn!("save {:?}: {e}", tab.path);
                    failed.push(format!("{} ({e})", tab.title));
                }
            }
        }
        cx.notify();
        failed
    }

    fn render_tab(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = &self.tabs[ix];
        let theme = cx.theme();
        let active = self.active == Some(ix);
        let dirty = tab.dirty;
        let group: SharedString = SharedString::from(format!("tab-{ix}"));
        div()
            .id(("tab", ix))
            .group(group.clone())
            .relative()
            .flex()
            .items_center()
            .gap_1()
            .h_full()
            .pl_3()
            .pr_1()
            .text_sm()
            .border_r_1()
            .border_color(theme.border)
            .cursor_pointer()
            .when(active, |d| {
                d.bg(theme.tab_active)
                    .text_color(theme.tab_active_foreground)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(2.))
                            .bg(theme.primary),
                    )
            })
            .when(!active, |d| {
                d.bg(theme.tab)
                    .text_color(theme.tab_foreground)
                    .hover(|s| s.bg(theme.list_hover))
            })
            .child(
                div()
                    .child(tab.title.clone())
                    .when(tab.read_only, |d| d.italic()),
            )
            .child(
                div()
                    .id(("tab-close", ix))
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .hover(|s| s.bg(theme.muted))
                    .child(
                        div()
                            .when(dirty, |d| {
                                d.group_hover(group.clone(), |s| s.invisible())
                                    .child(div().size(px(8.)).rounded_full().bg(theme.foreground))
                            })
                            .when(!dirty, |d| {
                                d.invisible().group_hover(group.clone(), |s| s.visible())
                            }),
                    )
                    .child(
                        div()
                            .absolute()
                            .invisible()
                            .group_hover(group.clone(), |s| s.visible())
                            .child(Icon::new(IconName::Close).xsmall()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(ix, window, cx);
                    })),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                if ev.is_middle_click() {
                    this.close(ix, window, cx);
                } else {
                    this.activate(ix, window, cx);
                }
            }))
    }
}

impl Render for Editors {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A next-frame callback registered while rendering runs once this frame was drawn
        // (one registered from an update would run before the change is drawn).
        if self.restore_draw_pending {
            self.restore_draw_pending = false;
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                weak.update(cx, |_, cx| cx.emit(EditorsEvent::RestoredDrawn))
                    .ok();
            });
        }
        let theme = cx.theme();
        let (bg, border, muted, tab_bar) = (
            theme.background,
            theme.border,
            theme.muted_foreground,
            theme.tab_bar,
        );
        let mono = theme.mono_font_family.clone();
        let Some(active) = self.active() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(bg)
                .text_color(muted)
                .text_sm()
                .child(div().text_xl().child("Iridis"))
                .child(hint("Go to File", "Ctrl+P", &mono))
                .child(hint("Go to Symbol", "Ctrl+Shift+O", &mono))
                .child(hint("Command Palette", "Ctrl+Shift+P", &mono))
                .child(hint("Open Folder", "Ctrl+O", &mono))
                .into_any_element();
        };
        let editor = Editor::new(&active.state).bordered(false).h_full();
        let tabs: Vec<_> = (0..self.tabs.len())
            .map(|ix| self.render_tab(ix, cx))
            .collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .child(
                div()
                    .id("tab-strip")
                    .h(px(34.))
                    .flex_none()
                    .flex()
                    .bg(tab_bar)
                    .border_b_1()
                    .border_color(border)
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(div().flex_1().min_h_0().child(editor))
            .into_any_element()
    }
}

fn hint(label: &'static str, keys: &'static str, mono: &SharedString) -> impl IntoElement {
    div()
        .flex()
        .gap_4()
        .child(div().w(px(160.)).text_right().child(label))
        .child(div().w(px(160.)).font_family(mono.clone()).child(keys))
}
