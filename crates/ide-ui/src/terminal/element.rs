//! Drawing a terminal screen (ADR 0412): a GPUI element that paints an
//! [`ide_term::Frame`] from cached shaped lines.
//!
//! Per frame, under the session's lock, [`Emu::snapshot`](ide_term::Emu::snapshot) copies
//! only the damaged rows. Each row is then drawn from a shaped line found by the row's
//! content hash: first in the row's own slot, then among the lines shaped for the previous
//! frame (a scrolled screen reuses every line it already shaped), and only otherwise shaped
//! anew. A steady screen shapes nothing; a `cat` scrolling a full screen per frame shapes
//! the new rows only. Backgrounds, the selection, the cursor and link underlines are quads
//! painted on the cell grid (cell width forced on the glyphs, so wide and combining
//! characters keep their columns).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::*;
use ide_term::emu::{Color, CursorShape, Frame, Row, Size as TermSize, attr};
use ide_term::session::SharedEmu;

/// Font size of terminal text.
pub const FONT_SIZE: f32 = 12.5;
/// Row height as a multiple of the font size.
const LINE_FACTOR: f32 = 1.4;
/// Left padding inside the terminal area.
pub const PAD_X: f32 = 6.;

/// Theme colours a terminal is drawn with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TermColors {
    pub fg: Hsla,
    pub bg: Hsla,
    pub cursor: Hsla,
    pub selection: Hsla,
    pub link: Hsla,
    pub dark: bool,
}

/// xterm's 16 colours, softened for the dark theme.
pub const DARK_ANSI: [u32; 16] = [
    0x1e1e1e, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xd0d0d0, 0x7f848e,
    0xff7a85, 0xb5e890, 0xffd68a, 0x82c4ff, 0xde9bf0, 0x7fd8e3, 0xffffff,
];
/// The light theme's 16 colours.
pub const LIGHT_ANSI: [u32; 16] = [
    0x000000, 0xc0392b, 0x2e7d32, 0x9a6700, 0x1f5fbf, 0x8e3fa8, 0x0f7c86, 0x6e6e6e, 0x555555,
    0xe53935, 0x388e3c, 0xb7791f, 0x1e88e5, 0xab47bc, 0x00838f, 0x111111,
];

/// `0xRRGGBB` of indexed colour `i` in the theme's palette.
pub fn indexed(i: u8, dark: bool) -> u32 {
    let table = if dark { &DARK_ANSI } else { &LIGHT_ANSI };
    match i {
        0..=15 => table[i as usize],
        16..=231 => {
            let n = i - 16;
            let c = |x: u8| if x == 0 { 0 } else { 55 + 40 * x as u32 };
            (c(n / 36) << 16) | (c((n / 6) % 6) << 8) | c(n % 6)
        }
        _ => {
            let g = 8 + 10 * (i - 232) as u32;
            (g << 16) | (g << 8) | g
        }
    }
}

/// The colour `c` resolves to.
pub fn resolve(c: Color, colors: &TermColors) -> Hsla {
    match c {
        Color::Foreground => colors.fg,
        Color::Background => colors.bg,
        Color::Indexed(i) => rgb(indexed(i, colors.dark)).into(),
        Color::Rgb(r, g, b) => rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into(),
    }
}

/// Cell metrics for a font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub cell_w: Pixels,
    pub line_h: Pixels,
}

/// The terminal's drawing state, kept by its view across frames.
#[derive(Default)]
pub struct TermGrid {
    /// The latest snapshot.
    pub frame: Frame,
    /// Shaped line per visible row, with the hash it was shaped for.
    lines: Vec<Option<(u64, ShapedLine)>>,
    /// Lines shaped for the previous frame, by hash (reused when rows move).
    previous: HashMap<u64, ShapedLine>,
    /// The palette and font these lines were shaped with.
    shaped_for: Option<(TermColors, SharedString)>,
    /// Metrics, once resolved.
    pub metrics: Option<Metrics>,
    /// The element's bounds as last laid out.
    pub bounds: Bounds<Pixels>,
    /// A link to underline: (row, first column, columns).
    pub hover: Option<(u16, u16, u16)>,
    /// Rows shaped in the last frame (perf counter, `docs/perf/c-06-terminal.md`).
    pub shaped_last: u32,
    /// Total snapshot + shaping time in the last frame, µs.
    pub prepaint_us: u32,
    /// Totals since the view was made (perf driver).
    pub stats: FrameStats,
}

/// Prepaint totals of a terminal view (`docs/perf/c-06-terminal.md`).
#[derive(Clone, Debug, Default)]
pub struct FrameStats {
    pub frames: u64,
    pub shaped: u64,
    pub prepaint_total_us: u64,
    pub prepaint_max_us: u32,
    /// The longest time between two prepaints, µs (a stalled UI thread shows here).
    pub max_gap_us: u64,
    /// Gaps between prepaints, µs (the first 4,096 after a reset).
    pub gaps_us: Vec<u32>,
    last: Option<std::time::Instant>,
}

impl FrameStats {
    fn record(&mut self, t0: std::time::Instant, us: u32, shaped: u32) {
        self.frames += 1;
        self.shaped += u64::from(shaped);
        self.prepaint_total_us += u64::from(us);
        self.prepaint_max_us = self.prepaint_max_us.max(us);
        if let Some(l) = self.last {
            let gap = t0.duration_since(l).as_micros().min(u64::MAX as u128) as u64;
            self.max_gap_us = self.max_gap_us.max(gap);
            if self.gaps_us.len() < 4096 {
                self.gaps_us.push(gap.min(u64::from(u32::MAX)) as u32);
            }
        }
        self.last = Some(t0);
    }
}

impl TermGrid {
    /// The viewport cell at window position `p`, and whether it is in the cell's right
    /// half; clamped to the grid.
    pub fn cell_at(&self, p: Point<Pixels>) -> Option<(u16, u16, bool)> {
        let m = self.metrics?;
        let size = self.frame.size;
        let x = f32::from(p.x - self.bounds.origin.x) - PAD_X;
        let y = f32::from(p.y - self.bounds.origin.y);
        let cw = f32::from(m.cell_w);
        let fx = (x / cw).max(0.);
        let col = (fx.floor() as i64).clamp(0, size.cols as i64 - 1) as u16;
        let row = ((y / f32::from(m.line_h)).floor() as i64).clamp(0, size.rows as i64 - 1) as u16;
        // Past the last column counts as its right half (a drag there selects it).
        let right = fx >= f32::from(size.cols) || fx.fract() > 0.5;
        Some((row, col, right))
    }

    /// The text of visible row `row`.
    pub fn row(&self, row: u16) -> Option<&Row> {
        self.frame.rows.get(row as usize)
    }
}

/// Resolves the cell metrics for the monospace `family`.
pub fn metrics(family: &SharedString, window: &mut Window) -> Metrics {
    let fs = px(FONT_SIZE);
    let id = window.text_system().resolve_font(&font(family.clone()));
    let cell_w = window
        .text_system()
        .ch_width(id, fs)
        .unwrap_or(px(FONT_SIZE * 0.6));
    Metrics {
        cell_w,
        line_h: px((FONT_SIZE * LINE_FACTOR).round()),
    }
}

/// The grid size that fits `bounds`.
pub fn fit(bounds: Bounds<Pixels>, m: Metrics) -> TermSize {
    let cols = ((f32::from(bounds.size.width) - PAD_X) / f32::from(m.cell_w)).floor();
    let rows = (f32::from(bounds.size.height) / f32::from(m.line_h)).floor();
    TermSize::new(rows.clamp(2., 1000.) as u16, cols.clamp(10., 2000.) as u16)
}

/// Called from prepaint when the grid no longer fits its bounds.
pub type OnResize = Rc<dyn Fn(TermSize, &mut App)>;

/// The element. See the module docs.
pub struct TermElement {
    emu: SharedEmu,
    grid: Rc<RefCell<TermGrid>>,
    colors: TermColors,
    family: SharedString,
    focused: bool,
    on_resize: OnResize,
}

impl TermElement {
    pub fn new(
        emu: SharedEmu,
        grid: Rc<RefCell<TermGrid>>,
        colors: TermColors,
        family: SharedString,
        focused: bool,
        on_resize: OnResize,
    ) -> Self {
        TermElement {
            emu,
            grid,
            colors,
            family,
            focused,
            on_resize,
        }
    }
}

fn text_runs(row: &Row, family: &SharedString, colors: &TermColors, out: &mut Vec<TextRun>) {
    out.clear();
    for r in &row.runs {
        let s = r.style;
        let mut color = resolve(s.fg, colors);
        if s.flags & attr::DIM != 0 {
            color.a *= 0.6;
        }
        let f = Font {
            weight: if s.flags & attr::BOLD != 0 {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            },
            style: if s.flags & attr::ITALIC != 0 {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..font(family.clone())
        };
        let under = s.flags & (attr::UNDERLINE | attr::DOUBLE_UNDERLINE | attr::UNDERCURL);
        out.push(TextRun {
            len: (r.end - r.start) as usize,
            font: f,
            color,
            background_color: None,
            underline: (under != 0).then_some(UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: s.flags & attr::UNDERCURL != 0,
            }),
            strikethrough: (s.flags & attr::STRIKE != 0).then_some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(color),
            }),
        });
    }
}

impl Element for TermElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let t0 = std::time::Instant::now();
        let mut g = self.grid.borrow_mut();
        let m = *g
            .metrics
            .get_or_insert_with(|| metrics(&self.family, window));
        g.bounds = bounds;
        let want = fit(bounds, m);
        let size = self.emu.lock().size();
        if want != size {
            drop(g);
            (self.on_resize)(want, cx);
            g = self.grid.borrow_mut();
        }
        {
            let mut e = self.emu.lock();
            if e.sync_deadline()
                .is_some_and(|d| d <= std::time::Instant::now())
            {
                e.flush_sync();
            }
            e.snapshot(&mut g.frame);
        }
        let key = (self.colors, self.family.clone());
        if g.shaped_for.as_ref() != Some(&key) {
            g.lines.clear();
            g.previous.clear();
            g.shaped_for = Some(key);
        }
        let g = &mut *g;
        let rows = g.frame.rows.len();
        g.lines.resize_with(rows, || None);
        let stale = g
            .frame
            .rows
            .iter()
            .zip(&g.lines)
            .any(|(row, l)| !matches!(l, Some((h, _)) if *h == row.hash));
        if !stale {
            g.shaped_last = 0;
            g.prepaint_us = t0.elapsed().as_micros().min(u32::MAX as u128) as u32;
            let us = g.prepaint_us;
            g.stats.record(t0, us, 0);
            return;
        }
        let mut previous = std::mem::take(&mut g.previous);
        // The lines of the last frame become the pool this frame draws from.
        for (h, l) in g.lines.iter_mut().flatten().map(|(h, l)| (*h, l.clone())) {
            previous.insert(h, l);
        }
        let mut runs = Vec::new();
        let mut shaped = 0;
        for (i, row) in g.frame.rows.iter().enumerate() {
            if matches!(&g.lines[i], Some((h, _)) if *h == row.hash) {
                continue;
            }
            let line = match previous.get(&row.hash) {
                Some(l) => l.clone(),
                None => {
                    shaped += 1;
                    text_runs(row, &self.family, &self.colors, &mut runs);
                    window.text_system().shape_line(
                        SharedString::from(row.text.clone()),
                        px(FONT_SIZE),
                        &runs,
                        Some(m.cell_w),
                    )
                }
            };
            g.lines[i] = Some((row.hash, line));
        }
        // Keep only what this frame shows for the next one.
        previous.clear();
        g.previous = previous;
        g.shaped_last = shaped;
        g.prepaint_us = t0.elapsed().as_micros().min(u32::MAX as u128) as u32;
        let us = g.prepaint_us;
        g.stats.record(t0, us, shaped);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let g = self.grid.borrow();
        let Some(m) = g.metrics else { return };
        let c = &self.colors;
        let (cw, lh) = (m.cell_w, m.line_h);
        let origin = bounds.origin + point(px(PAD_X), px(0.));
        let cell = |row: u16, col: u16, cols: u16| {
            Bounds::new(
                origin + point(cw * col as f32, lh * row as f32),
                size(cw * cols as f32, lh),
            )
        };
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            // Backgrounds.
            for (r, row) in g.frame.rows.iter().enumerate() {
                for run in &row.runs {
                    if run.style.bg != Color::Background {
                        window.paint_quad(fill(
                            cell(r as u16, run.col, run.cols),
                            resolve(run.style.bg, c),
                        ));
                    }
                }
            }
            // Selection.
            if let Some(s) = g.frame.selection {
                let cols = g.frame.size.cols;
                for r in s.start.0..=s.end.0 {
                    let (a, b) = if s.block {
                        (s.start.1.min(s.end.1), s.start.1.max(s.end.1))
                    } else {
                        (
                            if r == s.start.0 { s.start.1 } else { 0 },
                            if r == s.end.0 { s.end.1 } else { cols - 1 },
                        )
                    };
                    if b >= a {
                        window.paint_quad(fill(cell(r, a, b - a + 1), c.selection));
                    }
                }
            }
            // Text.
            for (r, line) in g.lines.iter().enumerate() {
                if let Some((_, l)) = line {
                    let _ = l.paint(
                        origin + point(px(0.), lh * r as f32),
                        lh,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
            // Link under the pointer (Ctrl/Cmd held).
            if let Some((r, col, n)) = g.hover {
                let b = cell(r, col, n);
                window.paint_quad(fill(
                    Bounds::new(
                        point(b.origin.x, b.origin.y + lh - px(2.)),
                        size(b.size.width, px(1.)),
                    ),
                    c.link,
                ));
            }
            // Cursor.
            if let Some(cur) = g.frame.cursor {
                let w = if cur.wide { 2 } else { 1 };
                let b = cell(cur.row, cur.col, w);
                match (cur.shape, self.focused) {
                    (CursorShape::Block, true) => {
                        window.paint_quad(fill(b, c.cursor));
                        // The character under the cursor, in the background colour.
                        if let Some(row) = g.frame.rows.get(cur.row as usize) {
                            let at = row.col_to_byte(cur.col);
                            let ch: String = row.text[at..].chars().take(1).collect();
                            if !ch.is_empty() && ch != " " {
                                let run = TextRun {
                                    len: ch.len(),
                                    font: font(self.family.clone()),
                                    color: c.bg,
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                };
                                let l = window.text_system().shape_line(
                                    ch.into(),
                                    px(FONT_SIZE),
                                    &[run],
                                    Some(cw),
                                );
                                let _ = l.paint(b.origin, lh, TextAlign::Left, None, window, cx);
                            }
                        }
                    }
                    (CursorShape::Beam, true) => {
                        window.paint_quad(fill(Bounds::new(b.origin, size(px(2.), lh)), c.cursor))
                    }
                    (CursorShape::Underline, true) => window.paint_quad(fill(
                        Bounds::new(
                            point(b.origin.x, b.origin.y + lh - px(2.)),
                            size(b.size.width, px(2.)),
                        ),
                        c.cursor,
                    )),
                    _ => window.paint_quad(outline(b, c.cursor, BorderStyle::Solid)),
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn palette_covers_256_colours() {
        assert_ne!(indexed(1, true), indexed(2, true));
        assert_eq!(indexed(16, true), 0);
        assert_eq!(indexed(231, false), 0xffffff);
        assert_eq!(indexed(232, true), 0x080808);
        let colors = TermColors {
            fg: rgb(0xffffff).into(),
            bg: rgb(0).into(),
            cursor: rgb(0xffffff).into(),
            selection: rgb(0x334455).into(),
            link: rgb(0x0000ff).into(),
            dark: true,
        };
        assert_eq!(resolve(Color::Foreground, &colors), colors.fg);
        assert_eq!(
            resolve(Color::Rgb(1, 2, 3), &colors),
            Hsla::from(rgb(0x010203))
        );
    }

    #[test]
    fn cells_from_positions() {
        let mut g = TermGrid {
            metrics: Some(Metrics {
                cell_w: px(8.),
                line_h: px(16.),
            }),
            bounds: Bounds::new(point(px(100.), px(50.)), size(px(806.), px(160.))),
            ..TermGrid::default()
        };
        g.frame.size = TermSize::new(10, 100);
        assert_eq!(
            g.cell_at(point(px(100. + PAD_X + 3.), px(51.))),
            Some((0, 0, false))
        );
        assert_eq!(
            g.cell_at(point(px(100. + PAD_X + 13.), px(50. + 33.))),
            Some((2, 1, true))
        );
        // Clamped to the grid; past the right edge is the last cell's right half.
        assert_eq!(g.cell_at(point(px(5000.), px(5000.))), Some((9, 99, true)));
        assert_eq!(g.cell_at(point(px(0.), px(0.))), Some((0, 0, false)));
        assert_eq!(fit(g.bounds, g.metrics.unwrap()), TermSize::new(10, 100));
    }
}
