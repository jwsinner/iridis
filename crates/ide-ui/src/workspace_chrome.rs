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

/// Appearance keys a new settings file explains (it keeps comment lines as they are).
const SETTINGS_HELP: &str = "\
# Appearance (applied when this file is saved; ADR 0452):
# ui.theme system|light|dark
# ui.font_family <family>       ui.font_size <px, 10 to 22>
# editor.font_family <family>   editor.font_size <px, 8 to 32>
";

impl Workspace {
    /// Opens `settings.txt` or `keymap.txt` from the app-data directory in an editor tab,
    /// writing a commented starting file first if there is none (one small write, on a
    /// command).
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
        if !path.exists() {
            let text = if name == crate::keymap::FILE {
                crate::keymap::template()
            } else {
                let mut t = crate::settings::Settings::load().to_text();
                t.push_str(SETTINGS_HELP);
                t
            };
            if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, text))
            {
                let msg = format!("Could not create {}: {e}", path.display());
                self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
                return;
            }
        }
        self.open_file(path, None, window, cx);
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
                "Settings applied"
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
