//! The app's asset source: gpui-kit's default component icons plus the few Lucide icons
//! the tests views use (ADR 0274), the removal action's `package-minus` (C-15), New
//! Project's `folder-plus` (C-16), Generate's wand, file and question icons (C-17), the
//! macro viewer's (C-18), Refactor's pencil, function, arrows, at-sign, replace, link, info
//! and moved-file icons (C-19), the debugger's toolbar icons (DBG-10) and the log point
//! diamond (DBG-05), the BEAM-only parts' raise, record and history icons (DBG-07), and
//! Help's question mark, sparkles, keyboard, archive, text file and shield (F-05a), and
//! the learning tools' graduation cap and light bulb (N-01), the supervision graph's
//! filter funnel and links waypoints (E-06), the pinned tab's pin (B-08), the Phoenix
//! view's route, database and table (C-23), and Go to Suspect's crosshair, the fix wrench
//! and the clause comparison's check and cross (O-02). Each
//! extra icon is a few hundred bytes of SVG embedded at compile
//! time; `AllAssets` would embed all 1,830 (about 1 MiB). The debugger's gutter glyphs (`iridis/*.svg`) are drawn for Iridis
//! (`debug_ui::gutter::SVGS`).

use std::borrow::Cow;

use gpui_kit::assets::Assets;
use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Activity,
        ArrowDownToLine,
        ArrowRight,
        ArrowRightLeft,
        ArrowUpFromLine,
        AtSign,
        Braces,
        Bug,
        BugPlay,
        ChevronsRight,
        Circle,
        CircleCheck,
        CircleDashed,
        CircleDot,
        CircleQuestionMark,
        CircleMinus,
        CirclePause,
        CirclePlay,
        CircleStop,
        CircleX,
        Clock,
        CornerDownLeft,
        Crosshair,
        Database,
        Diamond,
        Disc,
        FastForward,
        FileDiff,
        FileArchive,
        FileMinus,
        FilePen,
        FileText,
        FilePlus,
        FileSymlink,
        Files,
        FlaskConical,
        FolderPlus,
        Funnel,
        GitBranch,
        GitCompare,
        GraduationCap,
        Hammer,
        Hourglass,
        Info,
        Keyboard,
        Layers,
        Lightbulb,
        Link,
        MessageCircleQuestionMark,
        Package,
        PackageMinus,
        PencilLine,
        PhoneIncoming,
        Pin,
        RedoDot,
        Replace,
        Route,
        RotateCcw,
        ShieldAlert,
        ShieldCheck,
        Sparkles,
        SquareCheck,
        SquareFunction,
        Table,
        StepBack,
        StepForward,
        TextCursor,
        Trash,
        Unplug,
        Variable,
        WandSparkles,
        Waypoints,
        Wrench,
        Zap,
    ]
);

/// The extras, then the default component icons.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, svg)) = crate::debug_ui::gutter::SVGS
            .iter()
            .find(|(p, _)| *p == path)
        {
            return Ok(Some(Cow::Borrowed(svg.as_bytes())));
        }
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

/// Debug builds only (ADR 0939): gpui-kit's default icons are read at run time from the
/// gpui-kit-assets sources in the cargo registry, at the absolute path fixed when the app
/// was compiled (rust-embed without `debug-embed`; release builds embed them). When that
/// path is missing, as in a run container without the registry mounted where the build
/// container had it, every default icon is blank. Say so once, loudly, on stderr and in
/// the log, instead of leaving it to screenshots to show. One small file read at start.
pub fn check_default_icons() {
    #[cfg(debug_assertions)]
    if !matches!(Assets.load("icons/search.svg"), Ok(Some(_))) {
        let msg = "gpui-kit's default icons are missing: this debug build reads them from \
                   the cargo registry path it was compiled with. Run it where that path \
                   exists (in Docker: mount $HOME/.cargo at the build container's \
                   CARGO_HOME, e.g. -v $HOME/.cargo:/cargo:ro), or use a release build. \
                   See docs/testing/screenshots.md.";
        log::error!("{msg}");
        eprintln!("iridis: {msg}");
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::AssetSource as _;

    #[test]
    fn extra_and_default_icons_load() {
        for p in [
            "icons/circle-play.svg",
            "icons/zap.svg",
            "icons/disc.svg",
            "icons/corner-down-left.svg",
            "icons/arrow-right.svg",
            "icons/bug.svg",
            "icons/redo-dot.svg",
            "icons/arrow-down-to-line.svg",
            "icons/unplug.svg",
            "iridis/breakpoint.svg",
            "iridis/execution.svg",
            "icons/hourglass.svg",
            "icons/sparkles.svg",
            "icons/keyboard.svg",
            "icons/circle-question-mark.svg",
            "icons/file-archive.svg",
            "icons/file-text.svg",
            "icons/shield-check.svg",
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
            "icons/funnel.svg",
            "icons/waypoints.svg",
            "icons/route.svg",
            "icons/database.svg",
            "icons/table.svg",
        ] {
            assert!(matches!(super::AppAssets.load(p), Ok(Some(_))), "{p}");
        }
    }
}
