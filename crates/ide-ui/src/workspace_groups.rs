//! The workspace's side of B-08's commands: editor groups, tab commands and editor
//! toggles (ADRs 0776, 0778, 0779).

use gpui_kit::*;

use super::Workspace;
use crate::actions;
use crate::editor::groups::Dir;
use crate::editor::{EditorToggle, Editors};

/// Registers the commands on the workspace root.
pub(super) fn on_actions(el: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    /// A command that is one call on the editors.
    fn ed<A: Action>(
        el: Stateful<Div>,
        cx: &mut Context<Workspace>,
        f: impl Fn(&mut Editors, &mut Window, &mut Context<Editors>) + 'static,
    ) -> Stateful<Div> {
        el.on_action(cx.listener(move |this, _: &A, window, cx| {
            this.editors.update(cx, |e, cx| f(e, window, cx))
        }))
    }
    let el = ed::<actions::SplitRight>(el, cx, |e, w, cx| e.split(Dir::Right, None, w, cx));
    let el = ed::<actions::SplitDown>(el, cx, |e, w, cx| e.split(Dir::Down, None, w, cx));
    let el = ed::<actions::FocusGroupLeft>(el, cx, |e, w, cx| focus(e, Dir::Left, w, cx));
    let el = ed::<actions::FocusGroupRight>(el, cx, |e, w, cx| focus(e, Dir::Right, w, cx));
    let el = ed::<actions::FocusGroupUp>(el, cx, |e, w, cx| focus(e, Dir::Up, w, cx));
    let el = ed::<actions::FocusGroupDown>(el, cx, |e, w, cx| focus(e, Dir::Down, w, cx));
    let el = ed::<actions::FocusGroup1>(el, cx, |e, w, cx| e.focus_group_nth(0, w, cx));
    let el = ed::<actions::FocusGroup2>(el, cx, |e, w, cx| e.focus_group_nth(1, w, cx));
    let el = ed::<actions::FocusGroup3>(el, cx, |e, w, cx| e.focus_group_nth(2, w, cx));
    let el = ed::<actions::MoveTabToGroupLeft>(el, cx, |e, w, cx| e.move_tab_dir(Dir::Left, w, cx));
    let el =
        ed::<actions::MoveTabToGroupRight>(el, cx, |e, w, cx| e.move_tab_dir(Dir::Right, w, cx));
    let el = ed::<actions::MoveTabToGroupUp>(el, cx, |e, w, cx| e.move_tab_dir(Dir::Up, w, cx));
    let el = ed::<actions::MoveTabToGroupDown>(el, cx, |e, w, cx| e.move_tab_dir(Dir::Down, w, cx));
    let el = ed::<actions::CloseGroup>(el, cx, |e, w, cx| e.close_group(w, cx));
    let el = ed::<actions::CloseOtherGroups>(el, cx, |e, w, cx| e.close_other_groups(w, cx));
    let el = ed::<actions::ResetGroupSizes>(el, cx, |e, _, cx| e.equalize_groups(cx));
    let el = ed::<actions::CloseOtherTabs>(el, cx, |e, w, cx| e.close_other_tabs(w, cx));
    let el = ed::<actions::CloseTabsToLeft>(el, cx, |e, w, cx| e.close_tabs_beside(true, w, cx));
    let el = ed::<actions::CloseTabsToRight>(el, cx, |e, w, cx| e.close_tabs_beside(false, w, cx));
    let el = ed::<actions::FirstTab>(el, cx, |e, w, cx| e.first_last_tab(false, w, cx));
    let el = ed::<actions::LastTab>(el, cx, |e, w, cx| e.first_last_tab(true, w, cx));
    let el = ed::<actions::PinTab>(el, cx, |e, w, cx| e.toggle_pin(w, cx));
    let el = toggle::<actions::ToggleLineNumbers>(el, cx, EditorToggle::LineNumbers);
    let el = toggle::<actions::ToggleWhitespace>(el, cx, EditorToggle::Whitespace);
    let el = toggle::<actions::ToggleIndentGuides>(el, cx, EditorToggle::IndentGuides);
    let el = toggle::<actions::ToggleInlineDiagnostics>(el, cx, EditorToggle::InlineDiagnostics);
    toggle::<actions::ToggleSoftWrap>(el, cx, EditorToggle::SoftWrap)
}

/// Focus the group in `dir`, or say there is none.
fn focus(e: &mut Editors, dir: Dir, window: &mut Window, cx: &mut Context<Editors>) {
    if !e.focus_group_dir(dir, window, cx) && e.group_count() > 1 {
        cx.emit(crate::editor::EditorsEvent::Notice("No group there".into()));
    }
}

/// A toggle command: flips it in every editor and keeps it in `settings.txt`.
fn toggle<A: Action>(
    el: Stateful<Div>,
    cx: &mut Context<Workspace>,
    t: EditorToggle,
) -> Stateful<Div> {
    el.on_action(cx.listener(move |this, _: &A, window, cx| {
        let toggles = this.editors.update(cx, |e, cx| {
            e.toggle(t, window, cx);
            e.toggles()
        });
        cx.background_executor()
            .spawn(async move { crate::settings::Settings::update(|s| s.toggles = toggles) })
            .detach();
    }))
}
