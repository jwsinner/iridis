//! macOS-only pieces of the app shell: the menu bar and the resident-memory reading
//! (ADR 0372).
//!
//! A Cocoa app without a menu has an empty application menu: no Quit, no Hide, and Cmd+Q
//! works only where a key binding's context matches. GPUI builds the bar from
//! [`App::set_menus`] and shows each item's key equivalent from the keymap.

use gpui_kit::component::input;
use gpui_kit::*;

use crate::actions::{
    AboutPerformance, ExportDiagnostics, HideApp, HideOtherApps, NewProject, OpenFolder,
    OpenLogFolder, Quit, ShowAllApps, ToolchainDoctor, WhatsNew,
};
use crate::workspace::Workspace;

/// Installs the application, File, Edit and Help menus and their global handlers.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOtherApps, None),
    ]);
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOtherApps, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
    // Reached only when no window handled Quit: the Workspace handles it (asking about
    // unsaved files) whenever focus is inside it. When nothing is focused, ask the active
    // window's workspace the same question here rather than quitting without it.
    cx.on_action(|_: &Quit, cx| quit_via_workspace(cx));
    cx.set_menus([
        Menu::new("Iridis").items([
            MenuItem::action("Hide Iridis", HideApp),
            MenuItem::action("Hide Others", HideOtherApps),
            MenuItem::action("Show All", ShowAllApps),
            MenuItem::separator(),
            MenuItem::action("Quit Iridis", Quit),
        ]),
        // C-16: File → New Project (ADR 0487).
        Menu::new("File").items([
            MenuItem::action("New Project…", NewProject),
            MenuItem::action("Open Folder…", OpenFolder),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
        ]),
        // Help (F-05a; ADR 0633). AppKit adds its menu search field to a menu named Help.
        Menu::new("Help").items([
            MenuItem::action("What's New and Shortcuts", WhatsNew),
            MenuItem::separator(),
            MenuItem::action("Export Diagnostics…", ExportDiagnostics),
            MenuItem::action("Open Log Folder", OpenLogFolder),
            MenuItem::separator(),
            MenuItem::action("Elixir Toolchain…", ToolchainDoctor),
            MenuItem::action("About / Performance", AboutPerformance),
        ]),
    ]);
}

fn quit_via_workspace(cx: &mut App) {
    let Some(handle) = cx.active_window().or_else(|| cx.windows().first().copied()) else {
        cx.quit();
        return;
    };
    let done = handle.update(cx, |_, window, cx| {
        let ws = base::Root::read(window, cx)
            .view()
            .clone()
            .downcast::<Workspace>()
            .ok();
        match ws {
            Some(ws) => ws.update(cx, |ws, cx| {
                if ws.confirm_close(true, window, cx) {
                    cx.quit();
                }
            }),
            None => cx.quit(),
        }
    });
    if done.is_err() {
        cx.quit();
    }
}

/// Resident memory of this process in MiB (`proc_pidinfo` `PROC_PIDTASKINFO`), the number
/// Linux reads from `/proc/self/statm`. Activity Monitor's "Memory" column is the physical
/// footprint instead, which counts compressed pages and leaves out shared ones.
pub fn resident_memory_mib() -> Option<f64> {
    use std::mem::{MaybeUninit, size_of};
    let mut info = MaybeUninit::<libc::proc_taskinfo>::zeroed();
    let size = size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: `info` is a writable, correctly sized proc_taskinfo; getpid cannot fail.
    let got = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: proc_pidinfo wrote the whole struct when it returned its full size.
    (got == size).then(|| unsafe { info.assume_init() }.pti_resident_size as f64 / 1048576.0)
}
