//! Import from Neovim in the workspace (V-02): the action opens the dialog, and a save
//! gives Vim mode its new mappings at once (ADR 0749).

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::{AppContext as _, Context, ParentElement as _, Window};

use super::Workspace;

impl Workspace {
    /// Import from Neovim… (the palette, the first-run sheet).
    pub(super) fn import_from_neovim(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ws = cx.entity().downgrade();
        let vim_on = cx
            .try_global::<crate::editor::VimSetting>()
            .is_some_and(|v| v.0);
        let view = cx.new(|cx| crate::nvim_import::ImportView::new(ws, vim_on, cx));
        window.open_dialog(cx, move |dialog: Dialog, _, _| {
            dialog
                .title("Import from Neovim")
                .w(crate::nvim_import::WIDTH)
                .child(view.clone())
        });
    }

    /// keymap.txt has the new import: Vim mode reads its lines now (no restart).
    pub(crate) fn nvim_import_saved(
        &mut self,
        lines: Vec<String>,
        written: usize,
        turn_on: bool,
        cx: &mut Context<Self>,
    ) {
        cx.set_global(crate::editor::VimKeymap(lines));
        self.editors.update(cx, |e, cx| e.reload_vim_keymap(cx));
        if turn_on {
            super::set_vim_setting(true, cx);
        }
        let msg = format!(
            "Imported {written} mapping{} from Neovim into keymap.txt{}",
            if written == 1 { "" } else { "s" },
            if turn_on { "; Vim mode is on" } else { "" }
        );
        self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
    }
}
