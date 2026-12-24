//! The first window's size (ADR 0660): 1360 × 860 when it fits, otherwise as large as fits,
//! centred in the display's work area (the screen without the taskbar or dock).
//!
//! The window's place is remembered (ZED-20, ADR 1157): at close, its bounds and whether it
//! was maximised or full screen go to `window.txt` in the data folder, and the next launch
//! opens there, clamped to the screens there are now (ZED-21): onto the screen it overlaps
//! most, or the primary one when its screen is gone, no larger than that screen's work area
//! and wholly inside it. Without screen information (Wayland) only the size is restored.
//!
//! On Windows the size GPUI is given is the client area, and the title bar and borders are
//! added around it, half above and half below. So a client area as tall as the work area
//! made a window taller than the screen, cut off at the top and the bottom (founder report,
//! 2026-12-22). There the frame's room is kept free too.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Bounds, Pixels, Size, WindowBounds, point, px, size};

// Logical px. Named here, not design tokens: they size the OS window, not a view.
const PREFERRED_W: f32 = 1360.;
const PREFERRED_H: f32 = 860.;
/// Without screen information (Wayland): a size that fits a 1280 × 800 logical laptop
/// screen (1920 × 1200 at 150 %), title bar and panel included (ZED-21).
const NO_SCREEN_W: f32 = 1280.;
const NO_SCREEN_H: f32 = 720.;
/// The window's minimum size (main.rs).
pub const MIN_W: f32 = 640.;
pub const MIN_H: f32 = 400.;
/// Room left free around the window, so it never touches the screen's edges.
const MARGIN_PX: f32 = 24.;
/// What the platform adds around the client area: on Windows the title bar (about 31
/// logical px on Windows 10 and 11) and the resize borders (about 8 px on each side);
/// elsewhere the size given is the whole window.
const FRAME_W: f32 = if cfg!(windows) { 16. } else { 0. };
const FRAME_H: f32 = if cfg!(windows) { 40. } else { 0. };

/// The size the window opens at when the screen has room for it.
pub const PREFERRED: Size<Pixels> = Size {
    width: px(PREFERRED_W),
    height: px(PREFERRED_H),
};

const FRAME: Size<Pixels> = Size {
    width: px(FRAME_W),
    height: px(FRAME_H),
};

const NO_SCREEN: Size<Pixels> = Size {
    width: px(NO_SCREEN_W),
    height: px(NO_SCREEN_H),
};

const MIN: Size<Pixels> = Size {
    width: px(MIN_W),
    height: px(MIN_H),
};

/// The file the window's place is kept in.
const FILE: &str = "window.txt";

/// The client size for a work area of `visible`, with `frame` the platform's frame.
fn fit(visible: Size<Pixels>, frame: Size<Pixels>) -> Size<Pixels> {
    let room = |v: Pixels, f: Pixels| (v - px(MARGIN_PX) - f).max(Pixels::ZERO);
    size(
        PREFERRED.width.min(room(visible.width, frame.width)),
        PREFERRED.height.min(room(visible.height, frame.height)),
    )
}

/// The first window's bounds: the remembered place clamped to the screens there are now,
/// or the preferred size centred on the primary display.
pub fn initial_bounds(cx: &App, saved: Option<WindowBounds>) -> WindowBounds {
    let primary = cx.primary_display().map(|d| d.visible_bounds());
    let mut screens: Vec<Bounds<Pixels>> = primary.into_iter().collect();
    screens.extend(
        cx.displays()
            .iter()
            .map(|d| d.visible_bounds())
            .filter(|b| Some(*b) != primary),
    );
    match saved {
        Some(saved) => restore(saved, &screens, FRAME),
        None => WindowBounds::Windowed(first(&screens, FRAME)),
    }
}

/// The bounds for a first launch: the preferred size centred on the first screen.
fn first(screens: &[Bounds<Pixels>], frame: Size<Pixels>) -> Bounds<Pixels> {
    match screens.first() {
        Some(visible) => Bounds::centered_at(visible.center(), fit(visible.size, frame)),
        None => Bounds::new(point(Pixels::ZERO, Pixels::ZERO), NO_SCREEN),
    }
}

/// `saved` (the client area at the last close, with its state) placed on `screens` (work
/// areas, the primary first).
fn restore(saved: WindowBounds, screens: &[Bounds<Pixels>], frame: Size<Pixels>) -> WindowBounds {
    match saved {
        WindowBounds::Windowed(b) => WindowBounds::Windowed(clamp(b, screens, frame)),
        WindowBounds::Maximized(b) => WindowBounds::Maximized(clamp(b, screens, frame)),
        WindowBounds::Fullscreen(b) => WindowBounds::Fullscreen(clamp(b, screens, frame)),
    }
}

/// `b` moved and shrunk so it, frame included, lies in one of `screens`.
fn clamp(b: Bounds<Pixels>, screens: &[Bounds<Pixels>], frame: Size<Pixels>) -> Bounds<Pixels> {
    let Some(&first_screen) = screens.first() else {
        // No screen information: the size only, at least the minimum.
        let s = size(b.size.width.max(MIN.width), b.size.height.max(MIN.height));
        return Bounds::new(point(Pixels::ZERO, Pixels::ZERO), s);
    };
    let overlap = |s: &Bounds<Pixels>| {
        let i = s.intersect(&b);
        f32::from(i.size.width.max(Pixels::ZERO)) * f32::from(i.size.height.max(Pixels::ZERO))
    };
    let best = screens
        .iter()
        .copied()
        .map(|s| (overlap(&s), s))
        .fold((0.0f32, first_screen), |a, x| if x.0 > a.0 { x } else { a });
    let (area, screen) = best;
    let room = size(
        (screen.size.width - frame.width).max(Pixels::ZERO),
        (screen.size.height - frame.height).max(Pixels::ZERO),
    );
    let s = size(
        b.size.width.max(MIN.width).min(room.width),
        b.size.height.max(MIN.height).min(room.height),
    );
    if area <= 0.0 {
        // Its screen is gone: centred on the primary one.
        return Bounds::centered_at(screen.center(), s);
    }
    // The frame sits half on each side (ADR 0660).
    let (fw, fh) = (frame.width * 0.5, frame.height * 0.5);
    let x = b
        .origin
        .x
        .min(screen.right() - fw - s.width)
        .max(screen.left() + fw);
    let y = b
        .origin
        .y
        .min(screen.bottom() - fh - s.height)
        .max(screen.top() + fh);
    Bounds::new(point(x, y), s)
}

/// `window.txt`: `windowed|maximized|fullscreen x y width height` in logical px.
fn encode(w: WindowBounds) -> String {
    let (kind, b) = match w {
        WindowBounds::Windowed(b) => ("windowed", b),
        WindowBounds::Maximized(b) => ("maximized", b),
        WindowBounds::Fullscreen(b) => ("fullscreen", b),
    };
    let n = |p: Pixels| f32::from(p).round();
    format!(
        "{kind} {} {} {} {}\n",
        n(b.origin.x),
        n(b.origin.y),
        n(b.size.width),
        n(b.size.height)
    )
}

fn decode(text: &str) -> Option<WindowBounds> {
    let mut it = text.split_whitespace();
    let kind = it.next()?;
    let mut num = || {
        it.next()?
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && v.abs() < 100_000.)
    };
    let (x, y, w, h) = (num()?, num()?, num()?, num()?);
    if w <= 0. || h <= 0. {
        return None;
    }
    let b = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    match kind {
        "windowed" => Some(WindowBounds::Windowed(b)),
        "maximized" => Some(WindowBounds::Maximized(b)),
        "fullscreen" => Some(WindowBounds::Fullscreen(b)),
        _ => None,
    }
}

fn file() -> Option<PathBuf> {
    crate::paths::data_dir().map(|d| d.join(FILE))
}

/// The place remembered at the last close (one small read, at startup).
pub fn load() -> Option<WindowBounds> {
    load_from(&file()?)
}

fn load_from(path: &Path) -> Option<WindowBounds> {
    decode(&std::fs::read_to_string(path).ok()?)
}

/// Remembers the window's place (at close; a few bytes through the safe writer).
pub fn save(w: WindowBounds) {
    let Some(path) = file() else { return };
    if load_from(&path) == Some(w) {
        return;
    }
    if let Err(e) = save_to(&path, w) {
        log::warn!("could not remember the window's place: {e}");
    }
}

fn save_to(path: &Path, w: WindowBounds) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-session");
    ide_write::write(path, encode(w).as_bytes(), &OPTS).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN_FRAME: Size<Pixels> = Size {
        width: px(16.),
        height: px(40.),
    };

    #[test]
    fn the_preferred_size_when_it_fits() {
        // A 1440 × 900 work area (the perf runs' Xvfb screen) keeps 1360 × 860.
        assert_eq!(
            fit(size(px(1440.), px(900.)), size(px(0.), px(0.))),
            PREFERRED
        );
        assert_eq!(fit(size(px(2560.), px(1400.)), WIN_FRAME), PREFERRED);
    }

    #[test]
    fn a_small_screen_gets_a_window_that_fits_frame_included() {
        // 1920 × 1080 at 150 %: 1280 × 720 logical, 672 tall without a 48 px taskbar.
        let visible = size(px(1280.), px(672.));
        let client = fit(visible, WIN_FRAME);
        assert_eq!(client, size(px(1240.), px(608.)));
        assert!(client.height + WIN_FRAME.height < visible.height);
        assert!(client.width + WIN_FRAME.width < visible.width);
        // 1366 × 768 at 100 %, taskbar 40.
        let client = fit(size(px(1366.), px(728.)), WIN_FRAME);
        assert_eq!(client, size(px(1326.), px(664.)));
    }

    fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    const NONE: Size<Pixels> = Size {
        width: px(0.),
        height: px(0.),
    };

    /// ZED-20: the place is kept as it was when it still fits.
    #[test]
    fn a_remembered_place_that_fits_is_kept() {
        let screens = [b(0., 0., 1920., 1050.)];
        for w in [
            WindowBounds::Windowed(b(100., 80., 1000., 700.)),
            WindowBounds::Maximized(b(10., 20., 1200., 800.)),
            WindowBounds::Fullscreen(b(0., 0., 1920., 1050.)),
        ] {
            assert_eq!(restore(w, &screens, NONE), w);
        }
    }

    /// ZED-21: clamped into the screen it overlaps most; a vanished screen's window goes
    /// to the primary one; never larger than the work area, frame included.
    #[test]
    fn a_remembered_place_is_clamped_to_the_screens_there_are_now() {
        let primary = b(0., 0., 1280., 672.);
        let right = b(1280., 0., 1920., 1050.);
        let screens = [primary, right];
        // Mostly on the right-hand screen, hanging off its bottom.
        let w = restore(
            WindowBounds::Windowed(b(1500., 600., 1000., 700.)),
            &screens,
            WIN_FRAME,
        );
        assert_eq!(w, WindowBounds::Windowed(b(1500., 330., 1000., 700.)));
        // On a screen that is gone (it was to the left): centred on the primary.
        let w = restore(
            WindowBounds::Maximized(b(-1900., 0., 1800., 1000.)),
            &screens,
            WIN_FRAME,
        );
        let WindowBounds::Maximized(m) = w else {
            panic!("{w:?}")
        };
        assert_eq!(m.size, size(px(1264.), px(632.)));
        assert_eq!(m.center(), primary.center());
        // Bigger than the screen it is on: shrunk to the work area less the frame.
        let w = restore(
            WindowBounds::Windowed(b(-50., -50., 3000., 3000.)),
            &[primary],
            WIN_FRAME,
        );
        assert_eq!(w, WindowBounds::Windowed(b(8., 20., 1264., 632.)));
        // Tiny: the minimum size.
        let w = restore(
            WindowBounds::Windowed(b(10., 10., 50., 50.)),
            &[primary],
            NONE,
        );
        assert_eq!(w, WindowBounds::Windowed(b(10., 10., 640., 400.)));
    }

    /// ZED-21: no screen information (Wayland): a first window fits a 1280 × 800 logical
    /// screen; a remembered one keeps its size.
    #[test]
    fn without_screens_the_size_fits_a_small_laptop() {
        let f = first(&[], NONE);
        assert!(f.size.width <= px(1280.) && f.size.height <= px(720.));
        let w = restore(
            WindowBounds::Windowed(b(300., 200., 1100., 650.)),
            &[],
            NONE,
        );
        assert_eq!(w, WindowBounds::Windowed(b(0., 0., 1100., 650.)));
    }

    #[test]
    fn the_place_file_round_trips_and_rejects_garbage() {
        for w in [
            WindowBounds::Windowed(b(-1200., 35., 1000., 700.)),
            WindowBounds::Maximized(b(0., 0., 1366., 728.)),
            WindowBounds::Fullscreen(b(1920., 0., 2560., 1440.)),
        ] {
            assert_eq!(decode(&encode(w)), Some(w));
        }
        for bad in [
            "",
            "windowed 1 2 3",
            "tiled 0 0 800 600",
            "windowed 0 0 0 600",
            "windowed 0 0 NaN 600",
            "windowed 0 0 inf 600",
            "windowed 0 0 1e9 600",
        ] {
            assert_eq!(decode(bad), None, "{bad}");
        }
        let dir = std::env::temp_dir().join(format!("hn-window-{}", std::process::id()));
        let path = dir.join("window.txt");
        let w = WindowBounds::Windowed(b(1., 2., 900., 600.));
        save_to(&path, w).unwrap();
        assert_eq!(load_from(&path), Some(w));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn never_negative() {
        let client = fit(size(px(10.), px(10.)), WIN_FRAME);
        assert_eq!(client, size(px(0.), px(0.)));
    }
}
