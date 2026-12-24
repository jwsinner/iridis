//! Keys for This View (`?`, Ctrl/Cmd+K Ctrl/Cmd+S; N-01; ADR 0700): a sheet with the keys
//! that work where the focus is, read from the live keymap when it opens.
//!
//! - **From data, not a list to maintain.** The rows are the keymap's bindings whose
//!   context matches the focused view's key contexts, the winning binding per keystroke
//!   (a user keymap line, or `NoAction`, beats the default), named by the palette's
//!   command table and otherwise by the action's own name. Bindings of the focused view
//!   come first, then those that work everywhere. Plain movement and editing keys
//!   (arrows, Home, Enter, Backspace …) are left out: everyone knows them.
//! - **Providers add sections.** A mode with keys of its own that do not live in the
//!   keymap's contexts (V-01's Vim mode, a Neovim import) calls [`register`] once at
//!   startup with a [`KeysProvider`]. When the sheet opens, each provider is asked for
//!   sections for the focused contexts; its sections are shown first, in registration
//!   order. A provider that has nothing for the view returns none.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    App, Global, InteractiveElement as _, KeyBinding, KeyContext, ParentElement as _, Pixels,
    SharedString, Styled as _, Window, div, px,
};

use crate::design::{self, TypeScale as _, space};

/// The sheet's width.
const WIDTH: Pixels = px(720.);
/// The tallest the list gets before it scrolls.
const LIST_MAX_H: Pixels = px(460.);

/// One key and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRow {
    /// The keys as this OS writes them (`⇧⌘P`, `Ctrl+Shift+P`, `g d`).
    pub keys: SharedString,
    /// What they do ("Go to Definition").
    pub label: SharedString,
}

/// A titled group of rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeySection {
    /// "Vim: Normal mode", "Editor", "Everywhere".
    pub title: SharedString,
    /// A line under the title, when one helps ("Press i to insert").
    pub note: Option<SharedString>,
    /// The rows, in display order.
    pub rows: Vec<KeyRow>,
}

/// A source of keys the keymap does not describe by context (V-01's Vim mode).
pub trait KeysProvider: 'static {
    /// Sections for the focused view, whose key contexts are `contexts` (outermost first,
    /// as `Window::context_stack` gives them). Empty when the provider has nothing here.
    fn sections(&self, contexts: &[KeyContext], cx: &App) -> Vec<KeySection>;
}

#[derive(Default)]
struct Providers(Vec<Rc<dyn KeysProvider>>);

impl Global for Providers {}

/// Adds `provider` to the sheet. Call once per provider, at startup.
pub fn register(cx: &mut App, provider: Rc<dyn KeysProvider>) {
    cx.default_global::<Providers>().0.push(provider);
}

/// Views by the key context that names them, innermost wins.
const VIEWS: &[(&str, &str)] = &[
    ("Workspace", "Workspace"),
    // The sidebar and the bottom dock (ADR 1020): a panel without its own context.
    ("Navigator", "Sidebar"),
    ("Dock", "Bottom Panel"),
    ("FileTree", "Files"),
    ("Terminal", "Terminal"),
    ("DiffView", "Diff"),
    ("RuntimeView", "Runtime"),
    ("RuntimeGraph", "Supervision Graph"),
    ("AppBrowser", "Application"),
    ("SearchPanel", "Search"),
    ("Refactor", "Refactor"),
    ("ToolchainView", "Elixir Toolchain"),
    ("Generate", "Generate"),
    ("RemoveView", "Remove"),
    ("FetchPanel", "Dependencies"),
    ("PackageView", "Package"),
    ("NewProject", "New Project"),
    ("DiagnosticsView", "Diagnostics"),
    ("Picker", "Picker"),
    ("Input", "Editor"),
];

/// Keys left out: plain movement and editing, alone or with Shift.
const OBVIOUS: &[&str] = &[
    "up",
    "down",
    "left",
    "right",
    "home",
    "end",
    "pageup",
    "pagedown",
    "backspace",
    "delete",
    "enter",
    "tab",
    "space",
];

/// The name of the focused view (the innermost context that names one).
/// `None` when no view has the keyboard: only the window itself (a folder just opened,
/// no tab), so the sheet has only the keys that work everywhere (ADR 1168).
fn view_name(contexts: &[KeyContext]) -> Option<&'static str> {
    contexts
        .iter()
        .rev()
        .find_map(|c| {
            VIEWS
                .iter()
                .rev()
                .find(|(id, _)| c.contains(id))
                .map(|(_, name)| *name)
        })
        .filter(|n| *n != "Workspace")
}

/// The sheet's title: "Keys for Files", or "Keyboard Shortcuts" when no view has the
/// keyboard ("Keys for Workspace" named nothing a user can see; ADR 1168).
fn sheet_title(contexts: &[KeyContext]) -> SharedString {
    match view_name(contexts) {
        Some(n) => format!("Keys for {n}").into(),
        None => NO_VIEW_TITLE.into(),
    }
}

/// The title when no view has the keyboard.
const NO_VIEW_TITLE: &str = "Keyboard Shortcuts";
/// The note over the keys then: how to see a view's own keys.
const NO_VIEW_NOTE: &str = "These keys work everywhere. Click a panel or the editor, then \
                            open this sheet again for its own keys.";

/// "iridis::ToggleMacroViewer" → "Toggle Macro Viewer": Title Case, as the palette names
/// commands (ADR 1022), with its short words in lower case ("Keys for This View").
fn humanize(action: &str) -> String {
    /// Articles, conjunctions and short prepositions, lower case inside a name.
    const SMALL: &[&str] = &[
        "A", "An", "And", "As", "At", "By", "For", "From", "In", "Into", "Of", "On", "Or", "The",
        "To", "With",
    ];
    let name = action.rsplit("::").next().unwrap_or(action);
    let mut words: Vec<String> = Vec::new();
    for c in name.chars() {
        match words.last_mut() {
            Some(w) if !c.is_uppercase() => w.push(c),
            _ => words.push(c.to_string()),
        }
    }
    let mut out = String::with_capacity(name.len() + 8);
    for (i, w) in words.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if i > 0 && SMALL.contains(&w.as_str()) {
            out.push_str(&w.to_lowercase());
        } else {
            out.push_str(w);
        }
    }
    out
}

/// The view's and the workspace's rows from `bindings` (in keymap order), for the focused
/// `contexts`. `label` names an action (`None`: humanize its name).
fn collect<'a>(
    bindings: impl IntoIterator<Item = &'a KeyBinding>,
    contexts: &[KeyContext],
    mac: bool,
    label: &dyn Fn(&str) -> Option<SharedString>,
) -> (Vec<KeyRow>, Vec<KeyRow>) {
    // The outermost depth that is still the workspace (a binding there works everywhere).
    let workspace_depth = contexts
        .iter()
        .rposition(|c| c.contains(crate::actions::WORKSPACE))
        .map_or(0, |i| i + 1);
    // The winner per keystroke sequence: deepest context, then the last added.
    let mut winners: HashMap<String, (usize, &KeyBinding)> = HashMap::new();
    for b in bindings {
        let depth = match b.predicate() {
            Some(p) => match p.depth_of(contexts) {
                Some(d) => d,
                None => continue,
            },
            None => 0,
        };
        let keys = crate::keymap::format_keys(b.keystrokes(), mac);
        match winners.get(&keys) {
            Some((d, _)) if *d > depth => {}
            _ => {
                winners.insert(keys, (depth, b));
            }
        }
    }
    let mut view: Vec<(String, KeyRow)> = Vec::new();
    let mut everywhere: Vec<(String, KeyRow)> = Vec::new();
    for (keys, (depth, b)) in winners {
        let a = b.action();
        if gpui_kit::is_no_action(a) || gpui_kit::is_unbind(a) {
            continue;
        }
        if let [k] = b.keystrokes() {
            let m = k.modifiers();
            if !(m.control || m.alt || m.platform || m.function) && OBVIOUS.contains(&k.key()) {
                continue;
            }
        }
        let name = a.name();
        let text = label(name).unwrap_or_else(|| humanize(name).into());
        let row = KeyRow {
            keys: keys.into(),
            label: text,
        };
        let sort = row.label.to_lowercase();
        if depth > workspace_depth {
            view.push((sort, row));
        } else {
            everywhere.push((sort, row));
        }
    }
    let finish = |mut v: Vec<(String, KeyRow)>| -> Vec<KeyRow> {
        v.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.keys.cmp(&b.1.keys)));
        // One row per action label: its keys joined ("Ctrl+P or F1").
        let mut out: Vec<KeyRow> = Vec::with_capacity(v.len());
        for (_, r) in v {
            match out.last_mut() {
                Some(last) if last.label == r.label => {
                    last.keys = format!("{} or {}", last.keys, r.keys).into();
                }
                _ => out.push(r),
            }
        }
        out
    };
    (finish(view), finish(everywhere))
}

/// The sheet's sections for the focused `contexts`: the providers' first, then the
/// view's keys, then those that work everywhere.
pub(crate) fn sections(contexts: &[KeyContext], cx: &App) -> Vec<KeySection> {
    let names: HashMap<&'static str, &'static str> = crate::actions::COMMANDS
        .iter()
        .map(|c| ((c.action)().name(), c.name))
        .collect();
    let label = |action: &str| names.get(action).map(|n| SharedString::new_static(n));
    let (view, everywhere) = {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        collect(
            keymap.bindings(),
            contexts,
            cfg!(target_os = "macos"),
            &label,
        )
    };
    let mut out: Vec<KeySection> = cx
        .try_global::<Providers>()
        .map(|p| {
            p.0.iter()
                .flat_map(|p| p.sections(contexts, cx))
                .filter(|s| !s.rows.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let name = view_name(contexts);
    if let Some(name) = name
        && !view.is_empty()
    {
        out.push(KeySection {
            title: name.into(),
            note: None,
            rows: view,
        });
    }
    out.push(KeySection {
        title: "Everywhere".into(),
        note: name.is_none().then(|| NO_VIEW_NOTE.into()),
        rows: everywhere,
    });
    out
}

/// The focused view's contexts, without the palette's own when the sheet was asked for
/// from the palette.
fn focused_contexts(window: &Window) -> Vec<KeyContext> {
    let mut stack = window.context_stack();
    if let Some(i) = stack
        .iter()
        .position(|c| c.contains(crate::actions::PICKER))
    {
        stack.truncate(i);
    }
    stack
}

/// Opens the sheet for the view that has the focus now.
pub fn open(window: &mut Window, cx: &mut App) {
    let contexts = focused_contexts(window);
    let title = sheet_title(&contexts);
    crate::journey::shown("keys_sheet", &title);
    let sections = Rc::new(sections(&contexts, cx));
    window.open_dialog(cx, move |dialog: Dialog, _, cx| {
        let p = *design::colors(cx);
        let mut list = div().flex().flex_col().gap(space::S4);
        for s in sections.iter() {
            let rows = div()
                .grid()
                .grid_cols(2)
                .gap_x(space::S6)
                .children(s.rows.iter().map(|r| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(space::S2)
                        .h(design::size::ROW)
                        .border_b_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_ui()
                                .text_color(p.text)
                                .child(r.label.clone()),
                        )
                        .child(chips(&r.keys, cx))
                }));
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S1_5)
                    .child(design::ui::section_label(s.title.clone(), cx))
                    .children(s.note.clone().map(|n| {
                        div().text_small().text_color(p.text_muted).child(n)
                    }))
                    .child(rows),
            );
        }
        dialog
            .w(WIDTH)
            .title(title.clone())
            .child(
                div()
                    .id("keys-sheet")
                    .max_h(LIST_MAX_H)
                    .overflow_y_scrollbar()
                    .child(list),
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
                            .child("Every command is in the Command Palette. Change keys in Settings → Open Keymap File."),
                    )
                    .child(
                        Button::new("keys-close")
                            .label("Done")
                            .primary()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

/// `Ctrl+K Ctrl+S or F1` as key chips: one per chord, alternatives joined by "or".
fn chips(keys: &str, cx: &App) -> gpui_kit::Div {
    let muted = design::colors(cx).text_subtle;
    let mut row = div().flex().flex_none().items_center().gap(space::S1);
    for (i, alt) in keys.split(" or ").enumerate() {
        if i > 0 {
            row = row.child(div().text_caption().text_color(muted).child("or"));
        }
        row = row.children(
            alt.split(' ')
                .map(|c| design::ui::kbd(SharedString::from(c.to_owned()), cx)),
        );
    }
    row
}

#[cfg(test)]
mod tests {
    use gpui_kit::{KeyBinding, KeyContext};

    use super::{NO_VIEW_TITLE, collect, humanize, sheet_title, view_name};
    use crate::actions;

    fn ctx(s: &str) -> KeyContext {
        KeyContext::parse(s).expect("context")
    }

    #[test]
    fn the_focused_view_comes_first_and_the_winner_per_key_is_shown() {
        let bindings = vec![
            KeyBinding::new("ctrl-p", actions::QuickOpen, Some("Workspace")),
            KeyBinding::new("ctrl-shift-p", actions::CommandPalette, Some("Workspace")),
            KeyBinding::new("f1", actions::CommandPalette, Some("Workspace")),
            // The file tree's own key, and one that shadows the workspace's.
            KeyBinding::new("ctrl-c", actions::Save, Some("FileTree")),
            KeyBinding::new("ctrl-p", actions::CloseTab, Some("FileTree")),
            // Not for this view.
            KeyBinding::new("ctrl-x", actions::Quit, Some("Terminal")),
            // Obvious keys are left out.
            KeyBinding::new("down", actions::NextTab, Some("FileTree")),
        ];
        let stack = [ctx("Workspace"), ctx("FileTree")];
        let label = |a: &str| (a == "iridis::CommandPalette").then(|| "Command Palette".into());
        let (view, everywhere) = collect(&bindings, &stack, false, &label);
        let v: Vec<(&str, &str)> = view
            .iter()
            .map(|r| (r.label.as_ref(), r.keys.as_ref()))
            .collect();
        assert_eq!(v, [("Close Tab", "Ctrl+P"), ("Save", "Ctrl+C")]);
        let e: Vec<(&str, &str)> = everywhere
            .iter()
            .map(|r| (r.label.as_ref(), r.keys.as_ref()))
            .collect();
        assert_eq!(e, [("Command Palette", "Ctrl+Shift+P or F1")]);
        assert_eq!(view_name(&stack), Some("Files"));
        assert_eq!(sheet_title(&stack), "Keys for Files");
    }

    /// ADR 1168: with only the window focused the sheet does not say "Keys for
    /// Workspace", a name no user sees anywhere.
    #[test]
    fn with_no_view_focused_the_sheet_is_keyboard_shortcuts() {
        let stack = [ctx("Workspace")];
        assert_eq!(view_name(&stack), None);
        assert_eq!(sheet_title(&stack), NO_VIEW_TITLE);
        assert_eq!(sheet_title(&stack), "Keyboard Shortcuts");
        assert_eq!(sheet_title(&[]), "Keyboard Shortcuts");
        assert_eq!(
            sheet_title(&[ctx("Workspace"), ctx("Input")]),
            "Keys for Editor"
        );
    }

    #[test]
    fn names_read_like_words() {
        assert_eq!(humanize("iridis::ToggleMacroViewer"), "Toggle Macro Viewer");
        assert_eq!(
            humanize("input::MoveToStartOfLine"),
            "Move to Start of Line"
        );
    }

    #[test]
    fn the_default_keymap_gives_every_view_a_sheet() {
        let mut bindings = actions::default_bindings();
        bindings.extend(crate::file_tree::bindings());
        let label = |_: &str| None;
        let (_, everywhere) = collect(&bindings, &[ctx("Workspace")], false, &label);
        assert!(
            everywhere
                .iter()
                .any(|r| r.label.as_ref() == "Keys for This View"),
            "the sheet lists itself"
        );
    }
}
