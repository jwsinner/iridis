//! The workspace's side of N-01's commands: Apply Suggested Fix and Keys for This View.

use gpui_kit::*;

use super::Workspace;
use crate::actions;

/// Registers the commands on the workspace root.
pub(super) fn on_actions(el: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    el.on_action(
        cx.listener(|this, _: &actions::ApplySuggestedFix, window, cx| {
            let done = this
                .editors
                .update(cx, |e, cx| e.apply_suggested_fix(window, cx));
            match done {
                Ok(label) => this.status_notice(format!("Applied: {label}"), cx),
                Err(why) => this.status_notice(why, cx),
            }
        }),
    )
    .on_action(cx.listener(|_, _: &actions::KeysForThisView, window, cx| {
        crate::learn_ui::keys::open(window, cx)
    }))
}
