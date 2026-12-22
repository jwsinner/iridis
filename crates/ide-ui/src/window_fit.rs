//! The first window's size (ADR 0660): 1360 × 860 when it fits, otherwise as large as fits,
//! centred in the display's work area (the screen without the taskbar or dock).
//!
//! On Windows the size GPUI is given is the client area, and the title bar and borders are
//! added around it, half above and half below. So a client area as tall as the work area
//! made a window taller than the screen, cut off at the top and the bottom (founder report,
//! 2026-12-22). There the frame's room is kept free too.

use gpui_kit::{App, Bounds, Pixels, Size, point, px, size};

// Logical px. Named here, not design tokens: they size the OS window, not a view.
const PREFERRED_W: f32 = 1360.;
const PREFERRED_H: f32 = 860.;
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

/// The client size for a work area of `visible`, with `frame` the platform's frame.
fn fit(visible: Size<Pixels>, frame: Size<Pixels>) -> Size<Pixels> {
    let room = |v: Pixels, f: Pixels| (v - px(MARGIN_PX) - f).max(Pixels::ZERO);
    size(
        PREFERRED.width.min(room(visible.width, frame.width)),
        PREFERRED.height.min(room(visible.height, frame.height)),
    )
}

/// The first window's bounds on the primary display: its client area, centred so the
/// whole window, frame included, sits inside the work area.
pub fn initial_bounds(cx: &App) -> Bounds<Pixels> {
    match cx.primary_display() {
        Some(display) => {
            let visible = display.visible_bounds();
            let client = fit(visible.size, FRAME);
            Bounds::centered_at(visible.center(), client)
        }
        None => Bounds::new(point(Pixels::ZERO, Pixels::ZERO), PREFERRED),
    }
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

    #[test]
    fn never_negative() {
        let client = fit(size(px(10.), px(10.)), WIN_FRAME);
        assert_eq!(client, size(px(0.), px(0.)));
    }
}
