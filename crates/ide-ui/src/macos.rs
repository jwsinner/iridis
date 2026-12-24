//! macOS-only pieces of the app shell: the menu bar, the resident-memory reading (ADR
//! 0372), and a quit from outside Iridis (ADR 1280).
//!
//! A Cocoa app without a menu has an empty application menu: no Quit, no Hide, and Cmd+Q
//! works only where a key binding's context matches. GPUI builds the bar from
//! [`App::set_menus`] and shows each item's key equivalent from the keymap.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::input;
use gpui_kit::*;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{class, msg_send, sel};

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
    APP.with(|a| *a.borrow_mut() = Some(cx.to_async()));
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
    quit_asking(false, cx);
}

/// Quit, asking the active window's workspace first. `from_os`: a quit from outside Iridis
/// waits for the answer; when another question about leaving is open it is told no at once
/// (the open question stays; ADRs 1280, 1283).
fn quit_asking(from_os: bool, cx: &mut App) {
    let Some(handle) = cx.active_window().or_else(|| cx.windows().first().copied()) else {
        crate::workspace::quit_app(cx);
        return;
    };
    if from_os {
        // The question must be seen (ADR 1301): Iridis may be hidden (Cmd+H), its window
        // minimized or behind another app, and a Dock quit or a logout would then wait on
        // a question nobody sees.
        // SAFETY: a plain AppKit message on the main thread; `unhide:` does nothing for an
        // app that is not hidden.
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![app, unhide: std::ptr::null_mut::<AnyObject>()];
        }
        cx.activate(true);
    }
    let done = handle.update(cx, |_, window, cx| {
        if from_os {
            bring_forward(window);
        }
        let ws = base::Root::read(window, cx)
            .view()
            .clone()
            .downcast::<Workspace>()
            .ok();
        match ws {
            Some(ws) => ws.update(cx, |ws, cx| {
                if from_os && ws.leave_under_way(window, cx) {
                    log::info!("quit from outside Iridis: a question is already open: not now");
                    answer_terminate(false);
                } else if ws.confirm_close(true, window, cx) {
                    crate::workspace::quit_app(cx);
                }
            }),
            None => crate::workspace::quit_app(cx),
        }
    });
    if done.is_err() {
        crate::workspace::quit_app(cx);
    }
}

/// Un-minimizes `window` and brings it to the front as the key window (ADR 1301).
fn bring_forward(window: &mut Window) {
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
    if let Ok(h) = window.window_handle()
        && let RawWindowHandle::AppKit(h) = h.as_raw()
    {
        let view = h.ns_view.as_ptr().cast::<AnyObject>();
        // SAFETY: `view` is this window's live NSView (the handle borrows the window), on
        // the main thread; its window may be nil and is checked.
        unsafe {
            let w: *mut AnyObject = msg_send![view, window];
            if !w.is_null() {
                let mini: Bool = msg_send![w, isMiniaturized];
                if mini.as_bool() {
                    let _: () = msg_send![w, deminiaturize: std::ptr::null_mut::<AnyObject>()];
                }
            }
        }
    }
    window.activate_window();
}

thread_local! {
    /// The app, for a quit from outside Iridis (AppKit calls the delegate on the main
    /// thread, outside GPUI's callbacks).
    static APP: RefCell<Option<AsyncApp>> = const { RefCell::new(None) };
}

/// A quit from outside Iridis answered `NSTerminateLater` and waits for
/// `replyToApplicationShouldTerminate:` (ADR 1280).
static TERMINATE_PENDING: AtomicBool = AtomicBool::new(false);

const NS_TERMINATE_CANCEL: usize = 0;
const NS_TERMINATE_NOW: usize = 1;
const NS_TERMINATE_LATER: usize = 2;
/// `kCoreEventClass`, `kAEQuitApplication`, `kAEQuitReason`.
const AE_CORE: u32 = u32::from_be_bytes(*b"aevt");
const AE_QUIT: u32 = u32::from_be_bytes(*b"quit");
const AE_QUIT_REASON: u32 = u32::from_be_bytes(*b"why?");

/// Adds `applicationShouldTerminate:` to GPUI's app delegate class (ADR 1280), before the
/// app runs and the delegate is set: GPUI 0.1.23 handles only `applicationWillTerminate:`,
/// so a quit from the Dock, a logout or restart, or an Apple event ended running work and
/// unsaved text without the question Cmd+Q asks. Call before `application().run`.
pub fn install_terminate_hook() {
    let Some(class) = AnyClass::get(c"GPUIApplicationDelegate") else {
        log::warn!("no GPUIApplicationDelegate class: a quit from the Dock will not ask first");
        return;
    };
    let f: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize = should_terminate;
    // SAFETY: `f` has the signature the type string names (an NSUInteger return; self,
    // _cmd and one object argument), and the class is registered and alive for the
    // process. A method of that name already there is kept (`class_addMethod` adds none).
    let added = unsafe {
        let imp: Imp = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(f);
        objc2::ffi::class_addMethod(
            (class as *const AnyClass).cast_mut(),
            sel!(applicationShouldTerminate:),
            imp,
            c"Q@:@".as_ptr(),
        )
    };
    if !added.as_bool() {
        log::warn!("the app delegate already answers applicationShouldTerminate: kept");
    }
}

/// The Apple event being handled when it is a quit (the Dock, logout, restart, shutdown,
/// `osascript`), with its reason code if it has one. GPUI's own `cx.quit()` sends
/// `terminate:` with no Apple event.
fn quit_event() -> Option<u32> {
    // SAFETY: plain Foundation messages on the main thread; every object may be nil and is
    // checked before use.
    unsafe {
        let aem: *mut AnyObject = msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        if aem.is_null() {
            return None;
        }
        let ev: *mut AnyObject = msg_send![aem, currentAppleEvent];
        if ev.is_null() {
            return None;
        }
        let (class, id): (u32, u32) = (msg_send![ev, eventClass], msg_send![ev, eventID]);
        if class != AE_CORE || id != AE_QUIT {
            return None;
        }
        let why: *mut AnyObject = msg_send![ev, paramDescriptorForKeyword: AE_QUIT_REASON];
        Some(if why.is_null() {
            0
        } else {
            msg_send![why, enumCodeValue]
        })
    }
}

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    let Some(reason) = quit_event() else {
        // Iridis's own quit, already asked about (or an automated run).
        return NS_TERMINATE_NOW;
    };
    if TERMINATE_PENDING.swap(true, Ordering::SeqCst) {
        // An earlier one still waits for its answer.
        return NS_TERMINATE_CANCEL;
    }
    let reason = String::from_utf8_lossy(&reason.to_be_bytes()).into_owned();
    let asked = APP.with(|a| {
        let a = a.borrow();
        let Some(app) = a.as_ref() else {
            return false;
        };
        log::info!("quit from outside Iridis (reason {reason:?}): asking first");
        app.spawn(async move |cx| cx.update(|cx| quit_asking(true, cx)))
            .detach();
        true
    });
    if asked {
        // AppKit runs the run loop (modal panel mode) until the answer; the logout or
        // restart keeps its own timeout.
        NS_TERMINATE_LATER
    } else {
        TERMINATE_PENDING.store(false, Ordering::SeqCst);
        NS_TERMINATE_NOW
    }
}

/// Answers a quit from outside Iridis that waits (`quit`: go ahead). Whether one waited.
pub fn answer_terminate(quit: bool) -> bool {
    if !TERMINATE_PENDING.swap(false, Ordering::SeqCst) {
        return false;
    }
    log::info!(
        "quit from outside Iridis: {}",
        if quit { "quitting" } else { "staying" }
    );
    // SAFETY: on the main thread (GPUI's foreground), with a reply AppKit is waiting for.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, replyToApplicationShouldTerminate: Bool::new(quit)];
    }
    true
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
