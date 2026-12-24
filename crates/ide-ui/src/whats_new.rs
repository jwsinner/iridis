//! The first-run sheet: what's new in this edition and the keys worth knowing (F-05a;
//! ADR 0634).
//!
//! - **Once per edition.** `settings.txt`'s `ui.whats_new_seen` names the edition last shown
//!   ([`EDITION`]). The startup theme read already loads that file, so deciding costs no I/O
//!   ([`init`]); the sheet opens after the first screen (`ttw.s1`, or the first frame with
//!   no folder) and records itself as seen off the UI thread.
//! - **Help → What's New and Shortcuts** opens it again at any time.
//! - **Never in an automated run:** perf drivers and the UI driver (`GPUI_KIT_DRIVER`) need
//!   the window to themselves. `IRIDIS_WHATS_NEW=1` forces it (screenshots), `0` turns it
//!   off.
//! - **Shortcuts come from the live keymap**: each row names an action and shows the keys
//!   bound to it now (the user keymap included), formatted for this OS (⌘ on macOS, Ctrl
//!   elsewhere). A row whose action is unbound is left out, so the sheet cannot drift.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::actions::*;
use crate::design::{self, TypeScale as _, icon, radius, space};

/// The edition this build's sheet describes. Bump it when the sheet's content changes, so
/// users see it once more.
pub const EDITION: &str = "alpha-1";

/// Environment override: `1` always shows the sheet at startup, `0` never does.
pub const ENV: &str = "IRIDIS_WHATS_NEW";

/// The sheet's width.
const WIDTH: Pixels = px(780.);

type Lucide = gpui_kit::assets::IconName;

/// Show the sheet at startup (decided once, from the startup settings read).
static PENDING: AtomicBool = AtomicBool::new(false);

/// Decides from the edition the settings file says was seen. Call once, at startup.
pub fn init(seen: Option<&str>) {
    PENDING.store(
        should_show(seen, std::env::var(ENV).ok().as_deref(), automated()),
        Ordering::Relaxed,
    );
}

/// A perf driver or the UI driver runs the app: no one is there to read a sheet.
pub(crate) fn automated() -> bool {
    crate::perf::any_driver() || std::env::var_os("GPUI_KIT_DRIVER").is_some_and(|v| !v.is_empty())
}

/// The rule (see the module docs).
fn should_show(seen: Option<&str>, env: Option<&str>, automated: bool) -> bool {
    match env.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => !automated && seen != Some(EDITION),
    }
}

/// Whether the startup sheet is still to be shown; `true` once, then `false`.
pub fn take_pending() -> bool {
    PENDING.swap(false, Ordering::Relaxed)
}

/// Whether the startup sheet is still to be shown (without taking it).
pub fn pending() -> bool {
    PENDING.load(Ordering::Relaxed)
}

/// Records this edition as seen, off the UI thread.
fn mark_seen(cx: &mut App) {
    cx.background_executor()
        .spawn(async {
            crate::settings::Settings::update(|s| s.whats_new_seen = Some(EDITION.to_owned()));
        })
        .detach();
}

/// One headline feature.
struct Feature {
    icon: Lucide,
    title: &'static str,
    body: &'static str,
}

const FEATURES: &[Feature] = &[
    Feature {
        icon: Lucide::Bug,
        title: "A debugger built for the BEAM",
        body: "Breakpoints, stepping and variables under their Elixir names, on OTP 29. Only the paused process stops.",
    },
    Feature {
        icon: Lucide::PencilLine,
        title: "Safe refactoring",
        body: "Rename modules, functions and variables across the project, previewed, applied as one undo.",
    },
    Feature {
        icon: Lucide::Layers,
        title: "Macro viewer",
        body: "See what a macro expands to as you type, at the call site or inside the defmacro.",
    },
    Feature {
        icon: Lucide::RotateCcw,
        title: "Live reload, no restart",
        body: "Save, and the running Phoenix app or IEx session picks the change up. The VM keeps its state.",
    },
    Feature {
        icon: Lucide::FlaskConical,
        title: "Test cockpit",
        body: "Run or debug a test from the gutter, read the assertion diff, rerun what failed, or run stale tests on save.",
    },
    Feature {
        icon: Lucide::Activity,
        title: "Runtime view",
        body: "Browse the running app's supervision tree and processes, and inspect their state.",
    },
    Feature {
        icon: Lucide::WandSparkles,
        title: "Generators, previewed",
        body: "phx.gen.* and Igniter tasks run on a scratch copy first and show the diff before they write.",
    },
    Feature {
        icon: Lucide::FolderPlus,
        title: "New Project",
        body: "Mix, Phoenix and Igniter projects from options, with the exact command shown first.",
    },
];

/// One row of the shortcuts list: what it does, and the action whose keys it shows.
pub(crate) struct Shortcut {
    pub(crate) label: &'static str,
    pub(crate) action: fn() -> Box<dyn Action>,
}

pub(crate) const SHORTCUTS: &[Shortcut] = &[
    Shortcut {
        label: "Command Palette",
        action: || Box::new(CommandPalette),
    },
    Shortcut {
        label: "Go to File",
        action: || Box::new(QuickOpen),
    },
    Shortcut {
        label: "Go to Symbol",
        action: || Box::new(GoToSymbol),
    },
    Shortcut {
        label: "Find in Project",
        action: || Box::new(FindInProject),
    },
    Shortcut {
        label: "Go to Definition",
        action: || Box::new(input::GoToDefinition),
    },
    Shortcut {
        label: "Rename",
        action: || Box::new(RenameSymbol),
    },
    Shortcut {
        label: "Refactor This",
        action: || Box::new(RefactorThis),
    },
    Shortcut {
        label: "Macro Viewer",
        action: || Box::new(ToggleMacroViewer),
    },
    Shortcut {
        label: "Toggle Breakpoint",
        action: || Box::new(ToggleBreakpoint),
    },
    Shortcut {
        label: "Continue",
        action: || Box::new(DebugContinue),
    },
    Shortcut {
        label: "Step Over",
        action: || Box::new(DebugStepOver),
    },
    Shortcut {
        label: "Recompile in IEx",
        action: || Box::new(Recompile),
    },
    Shortcut {
        label: "Terminal",
        action: || Box::new(ShowTerminal),
    },
    Shortcut {
        label: "Format Document",
        action: || Box::new(FormatDocument),
    },
    Shortcut {
        label: "Problems",
        action: || Box::new(ToggleProblems),
    },
    Shortcut {
        label: "Settings",
        action: || Box::new(OpenSettingsFile),
    },
];

/// The keys bound to `action` now, as this OS writes them: at most two, the last added (a
/// user keymap line beats the default) last; Command Palette shows `Ctrl+Shift+P or F1`.
pub(crate) fn keys_for(action: &dyn Action, cx: &App) -> Vec<SharedString> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let mut out: Vec<SharedString> = Vec::new();
    for b in keymap.bindings_for_action(action) {
        let label: SharedString =
            crate::keymap::format_keys(b.keystrokes(), cfg!(target_os = "macos")).into();
        out.retain(|l| *l != label);
        out.push(label);
    }
    let skip = out.len().saturating_sub(2);
    out.drain(..skip);
    out
}

/// Opens the sheet. From the startup path it also records the edition as seen.
pub fn open(startup: bool, window: &mut Window, cx: &mut App) {
    if startup {
        mark_seen(cx);
    }
    // Labels are read once, when the sheet opens, not per frame.
    let keys: std::rc::Rc<Vec<(&'static str, Vec<SharedString>)>> = std::rc::Rc::new(
        SHORTCUTS
            .iter()
            .map(|s| (s.label, keys_for(&*(s.action)(), cx)))
            .filter(|(_, k)| !k.is_empty())
            .collect(),
    );
    let learning = crate::learn_ui::first_run::Learning::read(cx);
    window.open_dialog(cx, move |dialog: Dialog, _, cx| {
        let p = *design::colors(cx);
        let hero = div()
            .flex()
            .items_center()
            .gap(space::S3)
            .child(
                div()
                    .size(icon::XL)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius::LG)
                    .bg(p.info_tint)
                    .text_color(p.accent)
                    .child(Icon::new(Lucide::Sparkles).size(icon::LG)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S0_5)
                    .child(div().text_heading().text_color(p.text).child("Welcome to the Iridis alpha"))
                    .child(div().text_ui().text_color(p.text_muted).child(
                        "An Elixir-first IDE: native, fast, and built around the BEAM. Here is what to try first.",
                    )),
            );
        let features = div().grid().grid_cols(2).gap(space::S3).children(FEATURES.iter().map(|f| {
            div()
                .flex()
                .items_start()
                .gap(space::S2)
                .p(space::S2)
                .rounded(radius::MD)
                .child(
                    div()
                        .size(design::size::ICON_BUTTON)
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(radius::SM)
                        .bg(p.chip)
                        .text_color(p.link)
                        .child(Icon::new(f.icon).size(icon::MD)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().text_ui().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(f.title))
                        .child(div().text_small().text_color(p.text_muted).child(f.body)),
                )
        }));
        let shortcuts = div().grid().grid_cols(2).gap_x(space::S6).gap_y(space::S0_5).children(keys.iter().map(
            |(label, k)| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::S2)
                    .h(design::size::ROW)
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().text_ui().text_color(p.text).truncate().child(*label))
                    .child(chord_chips(k, cx))
            },
        ));
        dialog
            .w(WIDTH)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S5)
                    .child(hero)
                    // The one choice on the sheet comes first (ADR 1024): at 1280×720 the
                    // sheet scrolls, and a Neovim user must see it without scrolling.
                    .child(vim_row(cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S2)
                            .child(design::ui::section_label("What's New", cx))
                            .child(features),
                    )
                    .child(learning.render(cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S2)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::S1_5)
                                    .child(Icon::new(Lucide::Keyboard).size(icon::SM).text_color(p.text_muted))
                                    .child(design::ui::section_label("Keys Worth Knowing", cx))
                                    .child(design::ui::spacer())
                                    .child(
                                        div()
                                            .text_small()
                                            .text_color(p.text_subtle)
                                            .child("Change them in Settings → Open Keymap File"),
                                    ),
                            )
                            .child(shortcuts),
                    ),
            )
            .footer(
                DialogFooter::new()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_small()
                            .text_color(p.text_muted)
                            .child("Reopen this from Help → What's New and Shortcuts. Found a problem? Help → Export Diagnostics."),
                    )
                    .child(
                        Button::new("whats-new-start")
                            .label("Get Started")
                            .primary()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

/// "Use Vim keys?" with a switch (V-01, ADR 0683): turns Vim mode on or off at once and
/// saves `editor.vim`. Toggle Vim Mode in the palette changes it later.
fn vim_row(cx: &App) -> Div {
    use gpui_kit::component::switch::Switch;
    let p = *design::colors(cx);
    let on = cx
        .try_global::<crate::editor::VimSetting>()
        .is_some_and(|v| v.0);
    div()
        .flex()
        .items_center()
        .gap(space::S3)
        .p(space::S2)
        .rounded(radius::MD)
        .bg(p.inset)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_ui()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Use Vim keys?"),
                )
                .child(div().text_small().text_color(p.text_muted).child(
                    "Normal, insert and visual modes, operators, text objects, registers and :w. \
                     Off by default; Toggle Vim Mode in the palette changes it later.",
                )),
        )
        // Coming from Neovim (found on this machine): bring its mappings, leader and
        // options (V-02).
        .when(crate::nvim_import::found(), |d| {
            d.child(
                Button::new("whats-new-nvim")
                    .label("Import from Neovim…")
                    .ghost()
                    .small()
                    .on_click(|_, window, cx| {
                        window.close_dialog(cx);
                        window.dispatch_action(Box::new(crate::actions::ImportFromNeovim), cx);
                    }),
            )
        })
        .child(
            Switch::new("whats-new-vim")
                .checked(on)
                .accessibility_label("Use Vim keys")
                .on_change(|on, window, cx| {
                    crate::workspace::set_vim_setting(*on, cx);
                    window.refresh();
                }),
        )
}

/// Labels such as `⇧⌘P` or `Ctrl+K Ctrl+F` as key chips, one chip per chord, alternatives
/// joined by a muted "or".
fn chord_chips(alternatives: &[SharedString], cx: &App) -> Div {
    let muted = design::colors(cx).text_subtle;
    let mut row = div().flex().flex_none().items_center().gap(space::S1);
    for (i, keys) in alternatives.iter().enumerate() {
        if i > 0 {
            row = row.child(div().text_caption().text_color(muted).child("or"));
        }
        row = row.children(
            keys.split(' ')
                .map(|c| design::ui::kbd(SharedString::from(c.to_owned()), cx)),
        );
    }
    row
}

/// Help → What's New and Shortcuts, and the startup sheet.
impl crate::workspace::Workspace {
    /// After the first screen: the startup sheet, once (see the module docs).
    pub(crate) fn maybe_whats_new(
        &mut self,
        first_screen: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !first_screen || !pending() {
            return;
        }
        // Another dialog (trust, a probe failure) goes first; ask again at a later frame.
        if window.has_active_dialog(cx) {
            return;
        }
        if take_pending() {
            window.on_next_frame(|window, cx| open(true, window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EDITION, SHORTCUTS, should_show};

    #[test]
    fn shown_once_per_edition_never_in_automated_runs() {
        assert!(should_show(None, None, false), "first launch");
        assert!(should_show(Some("alpha-0"), None, false), "a newer edition");
        assert!(!should_show(Some(EDITION), None, false), "seen");
        assert!(!should_show(None, None, true), "a driver runs the app");
        assert!(should_show(Some(EDITION), Some("1"), true), "forced");
        assert!(!should_show(None, Some("0"), false), "turned off");
    }

    /// Every row of the sheet shows a key: its action has a default binding (so the sheet
    /// is never missing a row it promises), and the label follows the OS's notation.
    #[test]
    fn every_shortcut_row_has_a_default_binding() {
        let bindings = crate::actions::default_bindings();
        for s in SHORTCUTS {
            let a = (s.action)();
            let b = bindings
                .iter()
                .filter(|b| b.action().partial_eq(&*a))
                .last()
                .unwrap_or_else(|| panic!("{}: no default binding for {}", s.label, a.name()));
            let mac = crate::keymap::format_keys(b.keystrokes(), true);
            let other = crate::keymap::format_keys(b.keystrokes(), false);
            assert!(
                !mac.contains("Ctrl+") && !mac.contains("Alt+"),
                "{}: {mac}",
                s.label
            );
            assert!(!other.contains('⌘'), "{}: {other}", s.label);
        }
    }
}
