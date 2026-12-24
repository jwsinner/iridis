//! The unified title bar and toolbar (U-01; ADR 0453).
//!
//! One 40 px bar at the top of the window, in the manner of IntelliJ's New UI main toolbar
//! and Xcode's unified toolbar: the project and its branch on the left, a search field
//! (Quick Open) in the middle, run, test and stop and the panel toggles on the right. On
//! macOS it *is* the title bar: the window's title bar is transparent (GPUI's
//! `appears_transparent`) and the traffic lights sit in the bar's leading inset, vertically
//! centred. On Windows and Linux it sits under the system title bar (Linux keeps its look).
//!
//! Every button dispatches an existing action, so the toolbar adds no behaviour of its own and
//! everything it does is also in the palette and on a key.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use std::sync::atomic::{AtomicBool, Ordering};

use super::Workspace;
use crate::actions::{self, *};
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};

/// Where macOS draws the traffic lights in the bar: vertically centred in its 40 px.
pub(crate) const TRAFFIC_LIGHTS: Point<Pixels> = point(px(14.), px(13.));

/// A tooltip text built once (shortcut labels follow the OS, not the frame).
fn once(
    cell: &'static std::sync::OnceLock<SharedString>,
    f: impl FnOnce() -> String,
) -> SharedString {
    cell.get_or_init(|| SharedString::from(f())).clone()
}

macro_rules! tip {
    ($($arg:tt)*) => {{
        static CELL: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
        once(&CELL, || format!($($arg)*))
    }};
}

impl Workspace {
    pub(super) fn render_toolbar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *design::colors(cx);
        let project = self.root.is_some().then(|| self.status.read(cx).project());
        let git = self.status.read(cx).git().cloned();
        let running_app = self.runtime.service.read(cx).active();
        let running_tests = self.tests_ui.service.read(cx).active_run().is_some()
            || self.tests_ui.dock.read(cx).mix_active();
        let trusted = self.trust_ui.trusted;

        let widget = |id: &'static str| {
            let hover = p.hover;
            div()
                .id(id)
                .h(size::ICON_BUTTON)
                .flex()
                .items_center()
                .gap(space::S1_5)
                .px(space::S2)
                .rounded(radius::SM)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
        };
        let dispatch = |action: fn() -> Box<dyn Action>| {
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.dispatch_action(action(), cx)
            }
        };

        let leading = div()
            .flex()
            .items_center()
            .gap(space::S1)
            .min_w_0()
            .children(project.map(|name| {
                widget("toolbar-project")
                    .text_ui()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text)
                    .child(
                        Icon::new(IconName::FolderOpen)
                            .size(icon::SM)
                            .text_color(p.text_muted),
                    )
                    .child(div().truncate().child(name))
                    .tooltip(|window, cx| {
                        let t = tip!("Open Folder… ({})", actions::shortcut_label("Ctrl+O"));
                        gpui_kit::component::tooltip::Tooltip::new(t).build(window, cx)
                    })
                    .on_click(dispatch(|| Box::new(OpenFolder)))
            }))
            .children(git.map(|(branch, changed)| {
                widget("toolbar-branch")
                    .text_ui()
                    .text_color(p.text_muted)
                    .child(Icon::new(gpui_kit::assets::IconName::GitBranch).size(icon::SM))
                    .child(div().truncate().child(branch))
                    .when(changed > 0, |d| {
                        d.child(ui::badge(SharedString::from(changed.to_string()), None, cx))
                    })
                    .tooltip(|window, cx| {
                        let t = tip!("Changes ({})", actions::shortcut_label("Ctrl+Shift+G"));
                        gpui_kit::component::tooltip::Tooltip::new(t).build(window, cx)
                    })
                    .on_click(dispatch(|| Box::new(ShowChanges)))
            }));

        let search = {
            let hover = p.hover;
            div()
                .id("toolbar-search")
                .w(rems(22.))
                .max_w_full()
                .h(size::ICON_BUTTON)
                .flex()
                .items_center()
                .gap(space::S1_5)
                .px(space::S2)
                .rounded(radius::MD)
                .border_1()
                .border_color(p.border)
                .bg(p.inset)
                .cursor_pointer()
                .text_ui()
                .text_color(p.text_muted)
                .hover(move |s| s.bg(hover))
                .child(Icon::new(IconName::Search).size(icon::SM))
                .child(div().flex_1().truncate().child("Search files and commands"))
                .child(ui::kbd(actions::shortcut_label("Ctrl+P"), cx))
                .on_click(dispatch(|| Box::new(QuickOpen)))
        };

        let run_color = if trusted { p.success } else { p.text_subtle };
        let trailing = div()
            .flex()
            .items_center()
            .gap(space::S0_5)
            .child(
                ui::icon_button(
                    "toolbar-run",
                    IconName::Play,
                    "Run the app (mix run, or phx.server)",
                    cx,
                )
                .text_color(run_color)
                .on_click(dispatch(|| Box::new(RunApp))),
            )
            .child(
                // DBG-10: the same app under the debugger (ADR 0551); DBG-09: or attach
                // to the app that runs, without a restart (ADR 0919).
                ui::icon_button(
                    "toolbar-debug",
                    gpui_kit::assets::IconName::Bug,
                    tip!(
                        "Debug the app, or attach to the running one ({})",
                        actions::shortcut_label(actions::debug_keys::CONTINUE)
                    ),
                    cx,
                )
                .text_color(run_color)
                .on_click(dispatch(|| Box::new(DebugApp))),
            )
            .child(
                ui::icon_button(
                    "toolbar-test",
                    gpui_kit::assets::IconName::FlaskConical,
                    "Run All Tests",
                    cx,
                )
                .on_click(dispatch(|| Box::new(RunAllTests))),
            )
            .when(running_app || running_tests, |d| {
                d.child(
                    ui::icon_button("toolbar-stop", IconName::Square, "Stop", cx)
                        .text_color(p.danger)
                        .on_click(move |_, window, cx| {
                            if running_tests {
                                window.dispatch_action(Box::new(StopTestRun), cx);
                            }
                            if running_app {
                                window.dispatch_action(Box::new(StopApp), cx);
                            }
                        }),
                )
            })
            .child(div().w(space::S2))
            .child(
                ui::icon_button(
                    "toolbar-navigator",
                    IconName::PanelLeft,
                    tip!("Toggle Navigator ({})", actions::shortcut_label("Ctrl+B")),
                    cx,
                )
                .when(self.nav_visible, |d| d.text_color(p.text))
                .on_click(dispatch(|| Box::new(ToggleNavigator))),
            )
            .child(
                ui::icon_button(
                    "toolbar-terminal",
                    IconName::SquareTerminal,
                    tip!("Terminal ({})", actions::shortcut_label("Ctrl+`")),
                    cx,
                )
                .on_click(dispatch(|| Box::new(ShowTerminal))),
            )
            .child(
                ui::icon_button(
                    "toolbar-palette",
                    IconName::Settings2,
                    tip!(
                        "Command Palette ({})",
                        actions::shortcut_label("Ctrl+Shift+P")
                    ),
                    cx,
                )
                .on_click(dispatch(|| Box::new(CommandPalette))),
            )
            // Help (F-05a; ADR 0633). macOS has the Help menu in the menu bar instead.
            .when(!cfg!(target_os = "macos"), |d| {
                d.child(self.render_help_menu())
            });

        let content = div()
            .size_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::S3)
            .pr(space::S2)
            .child(leading.flex_1().min_w_0())
            .child(search)
            .child(div().flex_1().flex().justify_end().child(trailing));

        if cfg!(target_os = "macos") {
            gpui_kit::component::TitleBar::new()
                .h(size::TOOLBAR)
                .bg(p.chrome)
                .border_color(p.border)
                .child(content)
                .into_any_element()
        } else {
            let _ = window;
            div()
                .id("toolbar")
                .h(size::TOOLBAR)
                .flex_none()
                .flex()
                .items_center()
                .pl(space::S2)
                .bg(p.chrome)
                .border_b_1()
                .border_color(p.border)
                .child(content)
                .into_any_element()
        }
    }
}

impl Workspace {
    /// The toolbar's Help button and its menu: the macOS Help menu's items.
    fn render_help_menu(&self) -> impl IntoElement {
        let focus = self.focus.clone();
        Button::new("toolbar-help")
            .icon(Icon::new(gpui_kit::assets::IconName::CircleQuestionMark))
            .ghost()
            .small()
            .tooltip("Help")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                menu.action_context(focus.clone())
                    .menu("What's New and Shortcuts", Box::new(WhatsNew))
                    .separator()
                    .menu("Export Diagnostics…", Box::new(ExportDiagnostics))
                    .menu("Open Log Folder", Box::new(OpenLogFolder))
                    .separator()
                    .menu("Elixir Toolchain…", Box::new(ToolchainDoctor))
                    .menu("About / Performance", Box::new(AboutPerformance))
            })
    }
}

/// The commented key list at the end of `settings.txt` (ADR 1023): every setting, its
/// values, its default and the palette command that changes it, so the file is the
/// settings page. Lines starting with `#` are kept as they are.
const SETTINGS_HELP: &str = "\
# Every setting, with its default first. Delete a line to get the default back.
# Appearance applies when this file is saved; the others when Iridis next starts.
# The palette command in brackets after a key changes that setting at once.
#
# Appearance (ADR 0452):
# ui.theme system|light|dark            [Theme: Light / Dark / Follow System]
# ui.font_family <family>               ui.font_size <px, 10 to 22>
# editor.font_family <family>           editor.font_size <px, 8 to 32>
#
# Editor:
# editor.vim off|on                     [Toggle Vim Mode]
# editor.completion_accept both|tab|enter  [Completion: Accept with …]
# editor.line_numbers on|off            [Toggle Line Numbers]
# editor.whitespace off|on              [Toggle Whitespace]
# editor.indent_guides on|off           [Toggle Indent Guides]
# editor.inline_diagnostics on|off      [Toggle Inline Diagnostics]
# editor.soft_wrap off|on               [Toggle Soft Wrap]
# format.on_save off|on                 [Toggle Format on Save]
#
# Checks and tests:
# credo.on_save on|off                  [Toggle Credo on Save]
# tests.stale_on_save off|on            [Toggle Stale Tests on Save]
#
# Running and debugging:
# debug.enable_on_launch on|off         [Toggle Debugger on Launch]
#   Starts the app with +D on OTP 29 or later, so Debug attaches without a restart.
# warm.on_open off|on                   [Warm-Up on Open…]
# warm.test_env off|on                  warm.fetch_deps on|off
";

/// The help's first line: a file that has it already is left alone.
const SETTINGS_HELP_MARK: &str = "# Every setting, with its default first.";

/// A settings file written by a palette toggle has no key list yet: adds it once, at the
/// end, so the file documents every setting (ADR 1023). A file that is not a settings file
/// this build reads is left alone.
#[cfg(test)]
fn add_key_list(dir: &std::path::Path) -> Result<(), String> {
    // Under the settings lock, as every change to the file is (ADR 1188).
    crate::settings::with_lock(dir, || add_key_list_locked(dir))
}

fn add_key_list_locked(dir: &std::path::Path) -> Result<(), String> {
    let path = dir.join(crate::settings::FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    if text.contains(SETTINGS_HELP_MARK)
        || crate::settings::Settings::parse_checked(&text).is_none()
    {
        return Ok(());
    }
    let mut t = text;
    if !t.ends_with('\n') {
        t.push('\n');
    }
    t.push_str(SETTINGS_HELP);
    // In place this was a truncate-and-write: a full disk emptied the file.
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-settings");
    ide_write::write(&path, t.as_bytes(), &OPTS)
        .map(|_| ())
        .map_err(|e| ide_write::describe(&e))
}

/// Writes a commented starting `name` (`settings.txt` or `keymap.txt`) in `dir` if there is
/// none, and adds the key list to a settings file without it. Both steps under the settings
/// lock (ADR 1188): another Iridis may be writing the file at this moment, and a starting
/// file must not replace one it just made. Blocks on the lock: off the UI thread (ADR 1201).
fn make_user_file(dir: &std::path::Path, name: &'static str) -> Result<(), String> {
    let path = dir.join(name);
    crate::settings::with_lock(dir, || {
        if name == crate::settings::FILE
            && let Err(e) = add_key_list_locked(dir)
        {
            log::warn!(
                "settings: could not add the key list to {}: {e}",
                path.display()
            );
        }
        if path.exists() {
            return Ok(());
        }
        let text = if name == crate::keymap::FILE {
            crate::keymap::template()
        } else {
            let mut t = crate::settings::Settings::load().to_text();
            t.push_str(SETTINGS_HELP);
            t
        };
        const OPTS: ide_write::Options = ide_write::Options::new("iridis-settings");
        ide_write::write(&path, text.as_bytes(), &OPTS)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
}

/// Open Settings File or Open Keymap File is waiting for `settings.lock` (ADR 1242).
static OPENING_USER_FILE: AtomicBool = AtomicBool::new(false);

/// After this long waiting for the lock, the status bar says why nothing opened yet.
const LOCK_WAIT_NOTICE_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

const LOCK_WAIT_NOTICE: &str =
    "Waiting for another Iridis to finish with the settings: the file opens when it is done";

impl Workspace {
    /// Opens `settings.txt` or `keymap.txt` from the app-data directory in an editor tab,
    /// writing a commented starting file first if there is none (one small write, on a
    /// command, off the UI thread).
    pub(crate) fn open_user_file(
        &mut self,
        name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = crate::paths::data_dir() else {
            return;
        };
        let path = dir.join(name);
        // One at a time (ADR 1242): another click while the lock is held waits with it.
        if OPENING_USER_FILE.swap(true, Ordering::AcqRel) {
            self.status
                .update(cx, |s, cx| s.notice(LOCK_WAIT_NOTICE.into(), cx));
            return;
        }
        // On the settings writer (ADRs 1201, 1242): the lock waits for whoever holds it,
        // another Iridis or this one's import, across its fsync, on that one thread only,
        // never on the UI thread or a background-executor thread.
        let made = crate::settings::in_order(move || make_user_file(&dir, name));
        // Still waiting after a moment: say why nothing opens yet.
        let waiting = std::rc::Rc::new(std::cell::Cell::new(true));
        let still = waiting.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOCK_WAIT_NOTICE_AFTER).await;
            if still.get() {
                this.update(cx, |this, cx| {
                    this.status
                        .update(cx, |s, cx| s.notice(LOCK_WAIT_NOTICE.into(), cx));
                })
                .ok();
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let made = made.recv().await;
            waiting.set(false);
            OPENING_USER_FILE.store(false, Ordering::Release);
            let Ok(made) = made else { return };
            this.update_in(cx, |this, window, cx| {
                if let Err(e) = made {
                    let msg = format!("Could not create {}: {e}", path.display());
                    this.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                    return;
                }
                this.open_file(path, None, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// A saved editor file: the settings file applies its appearance at once; the keymap
    /// at the next launch (ADR 0454).
    pub(crate) fn user_file_saved(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let name = path.file_name().and_then(|n| n.to_str());
        if !matches!(name, Some(crate::settings::FILE | crate::keymap::FILE)) {
            return;
        }
        let Some(dir) = crate::paths::data_dir() else {
            return;
        };
        let parent = path.parent();
        let ours = parent == Some(dir.as_path())
            || parent.and_then(|p| p.canonicalize().ok()) == dir.canonicalize().ok();
        if !ours {
            return;
        }
        let msg = match name {
            Some(crate::settings::FILE) => {
                crate::design::reload(crate::settings::Settings::load().appearance, cx);
                "Settings saved: appearance applies now, other settings when Iridis next starts"
            }
            Some(crate::keymap::FILE) => {
                let text = std::fs::read_to_string(path).unwrap_or_default();
                match crate::keymap::parse(&text).1.first() {
                    Some((line, why)) => {
                        let msg = format!("keymap.txt line {line}: {why}");
                        self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                        return;
                    }
                    None => "Keymap saved: it applies when Iridis next starts",
                }
            }
            _ => return,
        };
        self.status
            .update(cx, |s, cx| s.notice(SharedString::new_static(msg), cx));
    }
}

#[cfg(test)]
mod settings_help_tests {
    use super::SETTINGS_HELP;

    /// Hardening Q (finding 9): adding the key list is a read-modify-write of
    /// `settings.txt`, so it takes `settings.lock` as every other change does. Here another
    /// writer (another Iridis's palette toggle) holds the lock, read the file before the
    /// append and writes its change after it. On main the append did not wait: it wrote first,
    /// and the other writer's file then lacked the key list (or, the other way round, the
    /// append wrote over the change).
    #[test]
    fn the_key_list_waits_for_the_settings_lock() {
        let d = std::env::temp_dir().join(format!("hq-settings-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let file = d.join(crate::settings::FILE);
        let before = crate::settings::Settings::default().to_text();
        std::fs::write(&file, &before).unwrap();
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(d.join("settings.lock"))
            .unwrap();
        lock.lock().unwrap();
        let dir = d.clone();
        let append = std::thread::spawn(move || super::add_key_list(&dir));
        std::thread::sleep(std::time::Duration::from_millis(300));
        // The other writer's change, from the text it read under the lock.
        let mut s = crate::settings::Settings::parse_checked(&before).unwrap();
        s.vim = true;
        std::fs::write(&file, s.to_text()).unwrap();
        drop(lock);
        append.join().unwrap().unwrap();
        let after = std::fs::read_to_string(&file).unwrap();
        let read = crate::settings::Settings::parse_checked(&after).unwrap();
        assert!(read.vim, "the other writer's change was lost:\n{after}");
        assert!(
            after.contains(SETTINGS_HELP),
            "the key list was lost:\n{after}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The settings file documents every setting (ADR 1023), and each palette command it
    /// names in brackets exists.
    #[test]
    fn the_key_list_names_every_setting_and_real_commands() {
        for key in crate::settings::USER_KEYS {
            assert!(
                SETTINGS_HELP.contains(&format!("# {key} "))
                    || SETTINGS_HELP.contains(&format!(" {key} ")),
                "{key} is not in the settings file's key list"
            );
        }
        let names: Vec<&str> = crate::actions::COMMANDS.iter().map(|c| c.name).collect();
        for part in SETTINGS_HELP.split('[').skip(1) {
            let inside = part.split(']').next().unwrap_or("");
            for cmd in inside.split(" / ") {
                let cmd = cmd.trim();
                let known = names.contains(&cmd)
                    || names.iter().any(|n| {
                        cmd.ends_with('…') && n.starts_with(cmd.trim_end_matches('…').trim_end())
                    })
                    || ["Light", "Dark", "Follow System"].contains(&cmd);
                assert!(known, "[{cmd}] is not a palette command");
            }
        }
        // Every line is a comment: a toggle's rewrite keeps them as they are.
        assert!(SETTINGS_HELP.lines().all(|l| l.starts_with('#')));
    }
}
