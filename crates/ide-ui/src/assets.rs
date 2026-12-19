//! The app's asset source: gpui-kit's default component icons plus the few Lucide icons
//! the tests views use (ADR 0274), the removal action's `package-minus` (C-15), New
//! Project's `folder-plus` (C-16), Generate's wand, file and question icons (C-17), the
//! macro viewer's (C-18) and Refactor's pencil, function, arrows, at-sign, replace, link,
//! info and moved-file icons (C-19). Each extra icon is a few hundred bytes of SVG embedded
//! at compile time; `AllAssets` would embed all 1,830 (about 1 MiB).

use std::borrow::Cow;

use gpui_kit::assets::Assets;
use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Activity,
        ArrowRightLeft,
        AtSign,
        Braces,
        ChevronsRight,
        Circle,
        CircleDashed,
        CircleMinus,
        CirclePlay,
        CircleStop,
        FileDiff,
        FileMinus,
        FilePen,
        FilePlus,
        FileSymlink,
        Files,
        FlaskConical,
        FolderPlus,
        GitBranch,
        GitCompare,
        Hammer,
        Hourglass,
        Info,
        Link,
        MessageCircleQuestionMark,
        Package,
        PackageMinus,
        PencilLine,
        Replace,
        RotateCcw,
        ShieldAlert,
        SquareCheck,
        SquareFunction,
        StepBack,
        StepForward,
        Trash,
        WandSparkles,
    ]
);

/// The extras, then the default component icons.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // The extras first: the default source reports an unknown path as an error.
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::AssetSource as _;

    #[test]
    fn extra_and_default_icons_load() {
        for p in [
            "icons/circle-play.svg",
            "icons/hourglass.svg",
            "icons/circle-check.svg",
            "icons/package-minus.svg",
            "icons/folder-plus.svg",
            "icons/wand-sparkles.svg",
            "icons/pencil-line.svg",
            "icons/square-function.svg",
            "icons/arrow-right-left.svg",
            "icons/at-sign.svg",
            "icons/replace.svg",
            "icons/link.svg",
            "icons/info.svg",
            "icons/file-symlink.svg",
            "icons/file-plus.svg",
            "icons/file-pen.svg",
            "icons/file-minus.svg",
            "icons/trash.svg",
            "icons/message-circle-question-mark.svg",
            "icons/undo-2.svg",
            "icons/redo-2.svg",
            "icons/copy.svg",
            "icons/external-link.svg",
            "icons/square-terminal.svg",
            "icons/folder-open.svg",
            "icons/folder.svg",
            "icons/file.svg",
            "icons/square.svg",
            "icons/search.svg",
            "icons/triangle-alert.svg",
            "icons/circle-x.svg",
        ] {
            assert!(matches!(super::AppAssets.load(p), Ok(Some(_))), "{p}");
        }
    }
}
