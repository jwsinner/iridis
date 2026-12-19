//! The app's asset source: gpui-kit's default component icons plus the few Lucide icons
//! the tests views use (ADR 0274), the removal action's `package-minus` (C-15) and the
//! macro viewer's (C-18). Each extra icon is a few hundred bytes of SVG embedded at compile
//! time; `AllAssets` would embed all 1,830 (about 1 MiB).

use std::borrow::Cow;

use gpui_kit::assets::Assets;
use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Activity,
        Braces,
        ChevronsRight,
        Circle,
        CircleDashed,
        CircleMinus,
        CirclePlay,
        CircleStop,
        FileDiff,
        Files,
        FlaskConical,
        GitBranch,
        GitCompare,
        Hammer,
        Hourglass,
        Package,
        PackageMinus,
        RotateCcw,
        ShieldAlert,
        SquareCheck,
        StepBack,
        StepForward,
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
        ] {
            assert!(super::AppAssets.load(p).unwrap().is_some(), "{p}");
        }
    }
}
