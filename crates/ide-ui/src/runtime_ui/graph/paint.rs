//! Drawing the supervision graph (E-06; ADR 0724): one custom element that culls to the
//! viewport and picks a level of detail by zoom.
//!
//! - **Cards** (zoom ≥ [`CARD_ZOOM`]): a rounded card per node, its kind stripe, status dot,
//!   badges, group stack and activity strip; text only at zoom ≥ [`TEXT_ZOOM`].
//! - **Dots** (below): one small square per occupied 3 px raster cell, so a frame showing
//!   all 10,000 nodes paints a few thousand quads, not 10,000 cards.
//! - **Edges** are orthogonal elbows drawn as thin quads (a parent stub, the bus and each
//!   child's stub); a node with its own pin gets a curve.
//! - **Text** is shaped once per node, line and size step and kept: a steady frame (pan,
//!   or zoom within a size step) shapes nothing and allocates nothing.
//!
//! The element only draws and routes input; all state lives in [`GraphView`].

use std::collections::HashMap;
use std::time::Instant;

use gpui_kit::accesskit::{Node, Role};
use gpui_kit::*;
use ide_runtime::helper::model::ChildState;

use super::layout::NONE;
use super::model::{BUCKETS, Kind, STRIP, STRIP_NONE};
use super::scene::{
    self, CARD_H, CARD_W, CARD_ZOOM, Corner, Orientation, Pt, Raster, Rect, TEXT_ZOOM, Visible,
    minimap_corner,
};
use super::{CALLOUT, FLASH, GraphView, Target};
use crate::design::Palette;
use crate::design::palette::heat;

/// Text sizes at zoom 1 (world units).
const LABEL_PX: f32 = 12.5;
const DETAIL_PX: f32 = 11.;
const BADGE_PX: f32 = 10.5;
/// Callouts are screen-sized (they do not scale with the zoom).
const CALLOUT_PX: f32 = 11.5;
/// Card insets and parts (world units).
const PAD: f32 = 10.;
const STRIPE: f32 = 3.;
const RADIUS: f32 = 6.;
const LABEL_TOP: f32 = 7.;
const LABEL_LH: f32 = 17.;
const DETAIL_TOP: f32 = 25.;
const DETAIL_LH: f32 = 14.;
const DOT_R: f32 = 3.5;
const STRIP_H: f32 = 4.;
const STACK: f32 = 4.;
const BADGE_H: f32 = 16.;
/// Font size steps are geometric (6 %): a zoom gesture reshapes at most every few frames.
const SIZE_STEP: f32 = 1.06;
/// Text lines kept before the cache starts over (a few zoom levels of a full screen).
const MAX_LINES: usize = 6000;
/// The minimap (screen pixels).
const MM_W: f32 = 196.;
const MM_H: f32 = 128.;
const MM_MARGIN: f32 = 12.;
/// Kept free under the minimap in the bottom-left corner: the footer is there.
const MM_FOOTER_CLEAR: f32 = 28.;
const MM_PAD: f32 = 8.;
const MM_DOT: f32 = 2.;
/// Dimmed nodes: a scrim of the background over the card.
const DIM_SCRIM: f32 = 0.68;
const EDGE_DIM: f32 = 0.35;
/// Satellite pills of the links overlay (world units).
const SAT_W: f32 = 120.;
const SAT_H: f32 = 22.;
/// Most overlay edges drawn in one frame: the first on screen, nearest the selection
/// first. Each is a stroked curve binned into tiles (about 3 µs); a hub linked to 10,000
/// workers would cost 30 ms a frame (ADR 0936).
pub const OVERLAY_DRAWN: usize = 1_000;
/// Most accessibility nodes listed (the visible cards first).
const A11Y_MAX: usize = 400;

/// Colours the canvas uses, taken from the palette once per render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub dark: bool,
    pub bg: Hsla,
    pub card: Hsla,
    pub app_card: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub selected: Hsla,
    pub focus: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub subtle: Hsla,
    pub link: Hsla,
    pub accent: Hsla,
    pub info: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub danger_tint: Hsla,
    pub warning_tint: Hsla,
    pub chip: Hsla,
    pub panel: Hsla,
    pub raised: Hsla,
    pub heat: [Hsla; BUCKETS],
}

impl Colors {
    pub fn of(p: &Palette) -> Colors {
        Colors {
            dark: p.dark,
            bg: p.editor,
            card: if p.dark { p.raised } else { p.editor },
            app_card: p.panel,
            border: p.border,
            border_strong: p.border_strong,
            selected: p.selected,
            focus: p.focus,
            text: p.text,
            muted: p.text_muted,
            subtle: p.text_subtle,
            link: p.link,
            accent: p.accent,
            info: p.info,
            success: p.success,
            warning: p.warning,
            danger: p.danger,
            danger_tint: p.danger_tint,
            warning_tint: p.warning_tint,
            chip: p.chip,
            panel: p.panel,
            raised: p.raised,
            heat: heat(p.dark),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Slot {
    Label,
    Detail,
    Restarts,
    Hidden,
}

struct Cached {
    line: ShapedLine,
    /// What it was shaped from: the text's length and a number (restarts, hidden count).
    tag: u64,
}

/// The minimap's dots, in minimap pixels, recomputed when the layout changes.
#[derive(Default)]
struct Minimap {
    dots: Vec<(Pt, u8)>,
    /// World → minimap: `mm = (world - origin) * scale + pad`.
    origin: Pt,
    scale: f32,
    /// Where it is on the canvas this frame (`None`: not drawn).
    rect: Option<Rect>,
    /// The corner it sits in: one without cards under it, kept while it stays clear
    /// (ADR 1169).
    corner: Corner,
    stale: bool,
}

/// What the element keeps between frames (owned by [`GraphView`]).
#[derive(Default)]
pub struct PaintCache {
    pub bounds: Bounds<Pixels>,
    vis: Visible,
    raster: Raster,
    lines: HashMap<(u64, Slot, i16), Cached>,
    lines_for: Option<(Colors, SharedString)>,
    callouts: HashMap<u64, (u32, ShapedLine)>,
    mm: Minimap,
    /// The selected node's synthetic accessibility node (the active descendant).
    a11y: Vec<u32>,
}

impl PaintCache {
    /// The layout moved: the minimap is redrawn from the new places.
    pub fn layout_changed(&mut self) {
        self.mm.stale = true;
    }

    /// Whether canvas point `p` is on the minimap.
    pub fn minimap_hit(&self, p: Pt) -> bool {
        self.mm.rect.is_some_and(|r| r.contains(p))
    }

    /// The world point under canvas point `p` on the minimap.
    pub fn minimap_world(&self, p: Pt) -> Option<Pt> {
        let r = self.mm.rect?;
        let s = self.mm.scale.max(1e-6);
        Some(Pt {
            x: (p.x - r.x - MM_PAD) / s + self.mm.origin.x,
            y: (p.y - r.y - MM_PAD) / s + self.mm.origin.y,
        })
    }
}

/// The canvas element.
pub struct GraphCanvas {
    view: Entity<GraphView>,
    colors: Colors,
}

impl GraphCanvas {
    pub fn new(view: Entity<GraphView>, colors: Colors) -> Self {
        GraphCanvas { view, colors }
    }
}

pub struct Prepainted {
    hitbox: Hitbox,
    /// Accessibility nodes of the cards in view (only while assistive tech is on).
    a11y: Vec<(u64, Node, bool)>,
}

impl Element for GraphCanvas {
    type RequestLayoutState = ();
    type PrepaintState = Prepainted;

    fn id(&self) -> Option<ElementId> {
        Some("runtime-graph-canvas".into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<Role> {
        Some(Role::Tree)
    }

    fn write_a11y_info(&self, node: &mut Node) {
        node.set_label("Supervision graph");
    }

    fn a11y_synthetic_children(
        &mut self,
        _prepaint: &mut Prepainted,
        builder: &mut gpui_kit::A11ySubtreeBuilder,
    ) {
        // The cards in view, as tree items (F-03a's rows carry the same labels), built in
        // prepaint (the view cannot be read here).
        for (key, node, selected) in _prepaint.a11y.drain(..) {
            let id = builder.synthetic_node_id(key);
            builder.push_child(id, node);
            if selected {
                builder.parent_node().set_active_descendant(id);
            }
        }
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
    ) -> Prepainted {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let colors = self.colors;
        let font = window.text_style().font();
        let a11y_on = window.is_a11y_active();
        let mut a11y = Vec::new();
        let animating = self.view.update(cx, |v, _| {
            let animating = v.prepaint_frame(bounds, colors, font, window);
            if a11y_on {
                v.a11y_children(&mut a11y);
            }
            animating
        });
        if animating {
            window.request_animation_frame();
        }
        Prepainted { hitbox, a11y }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        pre: &mut Prepainted,
        window: &mut Window,
        cx: &mut App,
    ) {
        let colors = self.colors;
        let hb = pre.hitbox.clone();
        let cursor = self.view.update(cx, |v, cx| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                v.paint_frame(&colors, window, cx);
            });
            v.cursor(&hb, window)
        });
        window.set_cursor_style(cursor, &hb);
        let view = self.view.downgrade();
        {
            let (view, hb) = (view.clone(), hb.clone());
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && hb.is_hovered(window) {
                    if ev.button == MouseButton::Left {
                        window.capture_pointer(hb.id);
                    }
                    view.update(cx, |v, cx| v.mouse_down(ev, window, cx)).ok();
                }
            });
        }
        {
            let (view, hb) = (view.clone(), hb.clone());
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase.bubble() {
                    let over = hb.is_hovered(window);
                    view.update(cx, |v, cx| v.mouse_move(ev, over, cx)).ok();
                }
            });
        }
        {
            let view = view.clone();
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                if phase.bubble() {
                    view.update(cx, |v, cx| v.mouse_up(ev, cx)).ok();
                }
            });
        }
        {
            let (view, hb) = (view.clone(), hb.clone());
            window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                if phase.bubble() && hb.is_hovered(window) {
                    view.update(cx, |v, cx| v.scroll(ev, cx)).ok();
                    cx.stop_propagation();
                }
            });
        }
        {
            let (view, hb) = (view, hb);
            window.on_mouse_event(move |ev: &PinchEvent, phase, window, cx| {
                if phase.bubble() && hb.is_hovered(window) {
                    view.update(cx, |v, cx| v.pinch(ev, cx)).ok();
                    cx.stop_propagation();
                }
            });
        }
    }
}

fn wpx(v: f32) -> Pixels {
    px(v)
}

/// Font size step for `size` (geometric, see [`SIZE_STEP`]).
fn size_step(size: f32) -> i16 {
    (size.max(1.).ln() / SIZE_STEP.ln()).round() as i16
}

fn step_size(step: i16) -> f32 {
    SIZE_STEP.powi(i32::from(step))
}

fn shape(
    window: &mut Window,
    text: SharedString,
    font: &Font,
    color: Hsla,
    size: f32,
    max_w: Option<f32>,
) -> ShapedLine {
    let run = |len| TextRun {
        len,
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let ts = window.text_system();
    let line = ts.shape_line(text.clone(), wpx(size), &[run(text.len())], None);
    let Some(max) = max_w else { return line };
    if f32::from(line.width()) <= max {
        return line;
    }
    let ell = ts.shape_line("…".into(), wpx(size), &[run("…".len())], None);
    let room = (max - f32::from(ell.width())).max(0.);
    let cut = line.closest_index_for_x(wpx(room)).min(text.len());
    let mut cut = cut;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut s = String::with_capacity(cut + 3);
    s.push_str(&text[..cut]);
    s.push('…');
    let len = s.len();
    ts.shape_line(s.into(), wpx(size), &[run(len)], None)
}

impl GraphView {
    /// Prepaint: the camera knows the canvas size, the move animation steps, the visible
    /// set is culled and missing text lines are shaped. Returns whether to animate on.
    fn prepaint_frame(
        &mut self,
        bounds: Bounds<Pixels>,
        colors: Colors,
        font: Font,
        window: &mut Window,
    ) -> bool {
        let t0 = Instant::now();
        let c0 = super::driver::cpu_now();
        self.paint.bounds = bounds;
        let size = Pt {
            x: f32::from(bounds.size.width),
            y: f32::from(bounds.size.height),
        };
        self.resized(size);
        let now = Instant::now();
        let mut animating = self.step_anim(now) | self.script_step();
        if animating {
            self.paint.layout_changed();
        }
        self.ghosts
            .retain(|(_, t)| now.saturating_duration_since(*t) < super::MOVE);
        self.flashes
            .retain(|f| now.saturating_duration_since(f.start) < CALLOUT);
        animating |= !self.ghosts.is_empty()
            || self
                .flashes
                .iter()
                .any(|f| now.saturating_duration_since(f.start) < FLASH);
        // Callouts that are still up (without a running flash) repaint once when they go.
        scene::cull(
            &self.model,
            &self.shown,
            &self.cam,
            size,
            &mut self.paint.vis,
        );
        // Text: reshaped when the theme or the font changed, else only what is missing.
        let fam = font.family.clone();
        if self.paint.lines_for.as_ref() != Some(&(colors, fam.clone())) {
            self.paint.lines.clear();
            self.paint.callouts.clear();
            self.paint.lines_for = Some((colors, fam));
        }
        let z = self.cam.zoom;
        let mut shaped = 0u32;
        if z >= TEXT_ZOOM {
            if self.paint.lines.len() > MAX_LINES {
                self.paint.lines.clear();
            }
            let bold = Font {
                weight: FontWeight::SEMIBOLD,
                ..font.clone()
            };
            let ls = size_step(LABEL_PX * z);
            let ds = size_step(DETAIL_PX * z);
            let bs = size_step(BADGE_PX * z);
            for k in 0..self.paint.vis.cards.len() {
                let v = self.paint.vis.cards[k];
                let n = &self.model.nodes[v as usize];
                let (label_c, detail_c) = match n.kind {
                    Kind::More => (colors.link, colors.muted),
                    Kind::Notice => (colors.muted, colors.muted),
                    _ if n.state == ChildState::Exited => (colors.text, colors.danger),
                    _ => (colors.text, colors.muted),
                };
                let text_w = (CARD_W - PAD - STRIPE - PAD - 2. * DOT_R - 6.) * z;
                let key = n.key;
                let entries = [
                    (
                        Slot::Label,
                        ls,
                        n.label.clone(),
                        label_c,
                        &bold,
                        n.label.len() as u64,
                    ),
                    (
                        Slot::Detail,
                        ds,
                        n.detail.clone(),
                        detail_c,
                        &font,
                        n.detail.len() as u64,
                    ),
                ];
                for (slot, st, text, color, f, tag) in entries {
                    let ok = self
                        .paint
                        .lines
                        .get(&(key, slot, st))
                        .is_some_and(|c| c.tag == tag && c.line.text == text);
                    if !ok && !text.is_empty() {
                        let line = shape(window, text, f, color, step_size(st), Some(text_w));
                        self.paint
                            .lines
                            .insert((key, slot, st), Cached { line, tag });
                        shaped += 1;
                    }
                }
                let hidden = hidden_children(n);
                let badges = [
                    (Slot::Restarts, u64::from(n.restarts), colors.warning),
                    (Slot::Hidden, hidden, colors.muted),
                ];
                for (slot, num, color) in badges {
                    if num == 0 {
                        continue;
                    }
                    let ok = self
                        .paint
                        .lines
                        .get(&(key, slot, bs))
                        .is_some_and(|c| c.tag == num);
                    if !ok {
                        let text: SharedString = match slot {
                            Slot::Restarts => format!("↻ {num}").into(),
                            _ if n.unfetched => "+".into(),
                            _ => format!("+{}", super::rows::grouped(num)).into(),
                        };
                        let line = shape(window, text, &bold, color, step_size(bs), None);
                        self.paint
                            .lines
                            .insert((key, slot, bs), Cached { line, tag: num });
                        shaped += 1;
                    }
                }
            }
        }
        if z >= CARD_ZOOM {
            for i in 0..self.flashes.len() {
                let f = &self.flashes[i];
                let have = self
                    .paint
                    .callouts
                    .get(&f.key)
                    .is_some_and(|(c, _)| *c == f.count);
                if !have {
                    let mut s = if f.count == 1 {
                        "restarted".to_owned()
                    } else {
                        format!("restarted · {}× this session", f.count)
                    };
                    if let Some(p) = f.previous {
                        s.push_str(" · was ");
                        s.push_str(&super::rows::pid_text(p));
                    }
                    let bold = Font {
                        weight: FontWeight::MEDIUM,
                        ..font.clone()
                    };
                    let line = shape(window, s.into(), &bold, colors.warning, CALLOUT_PX, None);
                    self.paint.callouts.insert(f.key, (f.count, line));
                    shaped += 1;
                }
            }
        }
        if self.overlay.on {
            for s in 0..self.overlay.satellites.len() {
                let key = 0x5A7E_0000_0000_0000 ^ (s as u64);
                let text = self.overlay.satellites[s].label.clone();
                let tag = text.len() as u64;
                let st = size_step(DETAIL_PX * z);
                let ok = self
                    .paint
                    .lines
                    .get(&(key, Slot::Detail, st))
                    .is_some_and(|c| c.line.text == text);
                if !ok && z >= TEXT_ZOOM {
                    let line = shape(window, text, &font, colors.muted, step_size(st), None);
                    self.paint
                        .lines
                        .insert((key, Slot::Detail, st), Cached { line, tag });
                    shaped += 1;
                }
            }
        }
        if self.paint.mm.stale || self.paint.mm.dots.is_empty() {
            self.minimap_dots(&colors);
        }
        // Accessibility: the cards in view (bounded), selection first.
        self.paint.a11y.clear();
        if let Some(s) = self.sel {
            self.paint.a11y.push(s);
        }
        for &v in &self.paint.vis.cards {
            if self.paint.a11y.len() >= A11Y_MAX {
                break;
            }
            if Some(v) != self.sel {
                self.paint.a11y.push(v);
            }
        }
        self.stats.shaped = shaped;
        self.frame_prepaint = t0.elapsed();
        self.prepaint_cpu = super::driver::cpu_since(c0);
        animating
    }

    fn minimap_dots(&mut self, colors: &Colors) {
        let _ = colors;
        let mm = &mut self.paint.mm;
        mm.stale = false;
        mm.dots.clear();
        let b = self.shown.bounds;
        if self.model.len() <= 1 || b.w <= 0. {
            return;
        }
        let s = ((MM_W - 2. * MM_PAD) / b.w).min((MM_H - 2. * MM_PAD) / b.h.max(1.));
        mm.scale = s;
        mm.origin = Pt { x: b.x, y: b.y };
        let mut raster = Raster::default();
        raster.reset(Pt { x: MM_W, y: MM_H });
        for v in 1..self.model.len() {
            let n = &self.model.nodes[v];
            let c = self.shown.center(v as u32);
            let p = Pt {
                x: (c.x - b.x) * s + MM_PAD,
                y: (c.y - b.y) * s + MM_PAD,
            };
            if raster.claim(p) {
                let tone = match (n.kind, n.state) {
                    (_, ChildState::Exited) => 3,
                    (Kind::App, _) => 1,
                    (Kind::Supervisor, _) => 2,
                    _ => 0,
                };
                mm.dots.push((p, tone));
            }
        }
    }

    fn cursor(&self, hb: &Hitbox, window: &Window) -> CursorStyle {
        let _ = (hb, window);
        match self.drag_kind() {
            Some(true) => CursorStyle::ClosedHand,
            Some(false) => CursorStyle::Arrow,
            None if self.hover.is_some() => CursorStyle::PointingHand,
            None => CursorStyle::Arrow,
        }
    }

    /// Paints a frame (no allocation unless text was shaped in prepaint or a pinned node's
    /// curve is in view).
    fn paint_frame(&mut self, c: &Colors, window: &mut Window, cx: &mut App) {
        let origin = self.paint.bounds.origin;
        let o = (f32::from(origin.x), f32::from(origin.y));
        let cam = self.cam;
        let z = cam.zoom;
        let now = Instant::now();
        let c0 = super::driver::cpu_now();
        let mut quads = 0u32;
        let mut texts = 0u32;
        let scr = |p: Pt| -> Point<Pixels> {
            let s = cam.to_screen(p);
            point(wpx(s.x + o.0), wpx(s.y + o.1))
        };
        let rect = |r: Rect| -> Bounds<Pixels> {
            let a = cam.to_screen(Pt { x: r.x, y: r.y });
            Bounds::new(
                point(wpx(a.x + o.0), wpx(a.y + o.1)),
                size(wpx(r.w * z), wpx(r.h * z)),
            )
        };
        window.paint_quad(fill(self.paint.bounds, c.bg));
        let model = &self.model;
        let place = &self.shown;
        if place.x.len() != model.len() || model.len() <= 1 {
            self.stats.quads = 1;
            self.stats.texts = 0;
            return;
        }
        let dim = self.any_dim;
        let lit = |v: u32| !dim || self.lit.get(v as usize).copied().unwrap_or(true);
        if z < CARD_ZOOM {
            // Dots.
            let size = Pt {
                x: f32::from(self.paint.bounds.size.width),
                y: f32::from(self.paint.bounds.size.height),
            };
            self.paint.raster.reset(size);
            let d = scene::DOT_CELL;
            for &v in &self.paint.vis.cards {
                let s = cam.to_screen(place.center(v));
                if !self.paint.raster.claim(s) {
                    continue;
                }
                let n = &model.nodes[v as usize];
                let mut col = self.node_tone(v, c);
                if !lit(v) {
                    col = col.opacity(EDGE_DIM);
                }
                let _ = n;
                window.paint_quad(fill(
                    Bounds::new(
                        point(wpx(s.x + o.0 - d / 2.), wpx(s.y + o.1 - d / 2.)),
                        size_px(d, d),
                    ),
                    col,
                ));
                quads += 1;
            }
            // The selection stays findable.
            if let Some(s) = self.sel.filter(|s| (*s as usize) < place.x.len()) {
                let p = cam.to_screen(place.center(s));
                let r = 5.;
                window.paint_quad(
                    outline(
                        Bounds::new(
                            point(wpx(p.x + o.0 - r), wpx(p.y + o.1 - r)),
                            size_px(2. * r, 2. * r),
                        ),
                        c.focus,
                        BorderStyle::Solid,
                    )
                    .corner_radii(wpx(r)),
                );
                quads += 1;
            }
        } else {
            // Edges first.
            let w = (z * 1.).clamp(1., 2.);
            let wl = (z * 2.).clamp(1.5, 3.);
            for k in 0..self.paint.vis.edges.len() {
                let v = self.paint.vis.edges[k];
                let p = model.parent(v);
                if p == NONE || p == 0 {
                    continue;
                }
                let on_path = self.path_lit.get(v as usize).copied().unwrap_or(false);
                let mut col = if on_path { c.accent } else { c.border_strong };
                if !lit(v) && !on_path {
                    col = col.opacity(EDGE_DIM);
                }
                let fresh = self.fade_in(v, now);
                if fresh < 1. {
                    col = col.opacity(fresh);
                }
                let width = if on_path { wl } else { w };
                let (a, b) = scene::ports(place.orientation, &place.card(p), &place.card(v));
                let (sa, sb) = (cam.to_screen(a), cam.to_screen(b));
                let (ax, ay, bx, by) = (sa.x + o.0, sa.y + o.1, sb.x + o.0, sb.y + o.1);
                if place.own_pin[v as usize] {
                    let mut path = PathBuilder::stroke(wpx(width));
                    path.move_to(point(wpx(ax), wpx(ay)));
                    let (c1, c2) = match place.orientation {
                        Orientation::LeftToRight => {
                            let m = (ax + bx) / 2.;
                            (point(wpx(m), wpx(ay)), point(wpx(m), wpx(by)))
                        }
                        Orientation::TopDown => {
                            let m = (ay + by) / 2.;
                            (point(wpx(ax), wpx(m)), point(wpx(bx), wpx(m)))
                        }
                    };
                    path.cubic_bezier_to(point(wpx(bx), wpx(by)), c1, c2);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, col);
                    }
                    quads += 1;
                    continue;
                }
                let h = width / 2.;
                match place.orientation {
                    Orientation::LeftToRight => {
                        let m = ((ax + bx) / 2.).round();
                        hline(window, ax, m, ay, h, col);
                        vline(window, m, ay, by, h, col);
                        hline(window, m, bx, by, h, col);
                    }
                    Orientation::TopDown => {
                        let m = ((ay + by) / 2.).round();
                        vline(window, ax, ay, m, h, col);
                        hline(window, ax, bx, m, h, col);
                        vline(window, bx, m, by, h, col);
                    }
                }
                quads += 3;
            }
            // Ghosts of nodes that left.
            for &(r, t) in &self.ghosts {
                let k = 1.
                    - (now.saturating_duration_since(t).as_secs_f32() / super::MOVE.as_secs_f32())
                        .min(1.);
                window.paint_quad(q(
                    rect(r),
                    c.card.opacity(k),
                    wpx(RADIUS * z),
                    c.border.opacity(k),
                    wpx(1.),
                    BorderStyle::Solid,
                ));
                quads += 1;
            }
            // Cards.
            for k in 0..self.paint.vis.cards.len() {
                let v = self.paint.vis.cards[k];
                let (q, t) = self.paint_card(v, c, &rect, now, window, cx);
                quads += q;
                texts += t;
            }
            // Links-and-monitors overlay.
            if self.overlay.on {
                let (q, t) = self.paint_overlay(c, &scr, window, cx);
                quads += q;
                texts += t;
            }
            // Restart callouts (screen-sized, beside their card).
            for f in &self.flashes {
                let Some(v) = model.of_key(f.key) else {
                    continue;
                };
                let Some((_, line)) = self.paint.callouts.get(&f.key) else {
                    continue;
                };
                let r = rect(place.card(v));
                let age = now.saturating_duration_since(f.start).as_secs_f32();
                let left = CALLOUT.as_secs_f32() - age;
                let k = left.clamp(0., 0.4) / 0.4;
                let (w, h) = (f32::from(line.width()) + 16., CALLOUT_PX + 10.);
                // Beside the card where its siblings are not: right of it left to right
                // (a worker has nothing there), above it top-down.
                let (x, y) = match self.orientation {
                    Orientation::LeftToRight => (
                        f32::from(r.origin.x + r.size.width) + 8.,
                        f32::from(r.origin.y) + (f32::from(r.size.height) - h) / 2.,
                    ),
                    Orientation::TopDown => (f32::from(r.origin.x), f32::from(r.origin.y) - h - 6.),
                };
                let b = Bounds::new(point(wpx(x), wpx(y)), size_px(w, h));
                window.paint_quad(q(
                    b,
                    Palette::over(c.warning_tint, c.raised).opacity(k),
                    wpx(h / 2.),
                    c.warning.opacity(k),
                    wpx(1.),
                    BorderStyle::Solid,
                ));
                let _ = line.paint(
                    point(wpx(x + 8.), wpx(y)),
                    wpx(h),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                quads += 1;
                texts += 1;
            }
        }
        quads += self.paint_minimap(c, window);
        self.stats.quads = quads;
        self.stats.texts = texts;
        let took = self.frame_prepaint + self.render_took + now.elapsed();
        super::GraphStats::push(&mut self.stats.frame_us, took);
        if c0.is_some() {
            let cpu = self.prepaint_cpu + self.render_cpu + super::driver::cpu_since(c0);
            super::GraphStats::push(&mut self.stats.frame_cpu_us, cpu);
        }
    }

    /// The colour of a node's kind (or its metric bucket when colouring is on).
    fn node_tone(&self, v: u32, c: &Colors) -> Hsla {
        let n = &self.model.nodes[v as usize];
        if self.metric != super::Metric::None
            && let Some(&b) = self.metrics.bucket.get(v as usize)
            && b != u8::MAX
        {
            return c.heat[b as usize];
        }
        match (n.kind, n.state) {
            (_, ChildState::Exited) => c.danger,
            (_, ChildState::Restarting) => c.warning,
            (Kind::App, _) => c.accent,
            (Kind::Supervisor, _) => c.info,
            (Kind::More | Kind::Notice, _) => c.subtle,
            _ => c.muted,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_card(
        &self,
        v: u32,
        c: &Colors,
        rect: &impl Fn(Rect) -> Bounds<Pixels>,
        now: Instant,
        window: &mut Window,
        cx: &mut App,
    ) -> (u32, u32) {
        let n = &self.model.nodes[v as usize];
        let z = self.cam.zoom;
        let r = self.shown.card(v);
        let b = rect(r);
        let (x, y) = (f32::from(b.origin.x), f32::from(b.origin.y));
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        let selected = self.sel == Some(v);
        let hovered = self.hover == Some(v);
        let lit = !self.any_dim || self.lit.get(v as usize).copied().unwrap_or(true);
        let fade = self.fade_in(v, now);
        let mut quads = 0;
        let mut texts = 0;
        let rad = wpx(RADIUS * z);
        // A group: two cards stacked behind it.
        if n.group && matches!(n.kind, Kind::Supervisor | Kind::App) {
            for i in [2., 1.] {
                let d = STACK * z * i;
                window.paint_quad(q(
                    Bounds::new(point(wpx(x + d), wpx(y + d)), size_px(w, h)),
                    c.card.opacity(fade),
                    rad,
                    c.border.opacity(fade),
                    wpx(1.),
                    BorderStyle::Solid,
                ));
                quads += 1;
            }
        }
        let metric = (self.metric != super::Metric::None)
            .then(|| self.metrics.bucket.get(v as usize).copied())
            .flatten()
            .filter(|b| *b != u8::MAX);
        let mut fill_c = match n.kind {
            Kind::App => c.app_card,
            Kind::More | Kind::Notice => c.bg,
            _ => c.card,
        };
        if n.state == ChildState::Exited {
            fill_c = Palette::over(c.danger_tint, fill_c);
        }
        if let Some(bk) = metric {
            fill_c = Palette::over(c.heat[bk as usize].opacity(HEAT_TINT), fill_c);
        }
        if selected {
            fill_c = c.selected;
        }
        let border_c = if selected {
            c.focus
        } else if hovered {
            c.border_strong
        } else if self.any_dim && lit && !self.query.is_empty() {
            c.link
        } else {
            c.border
        };
        let border_w = if selected || (self.any_dim && lit && !self.query.is_empty()) {
            2.
        } else {
            1.
        };
        // Restart flash: the card glows amber, a ring grows out of it.
        let flash = self
            .flashes
            .iter()
            .find(|f| f.key == n.key)
            .map(|f| now.saturating_duration_since(f.start).as_secs_f32() / FLASH.as_secs_f32())
            .filter(|t| *t < 1.);
        if let Some(t) = flash {
            let left = 1. - t;
            // Towards the theme's amber tint (mixing raw amber into a selected card's blue
            // turns it grey).
            let amber = Palette::over(c.warning.opacity(FLASH_AMBER), c.raised);
            fill_c = Palette::over(amber.opacity(left * FLASH_TINT), fill_c);
            let grow = 4. + t * 18.;
            window.paint_quad(
                outline(
                    Bounds::new(
                        point(wpx(x - grow), wpx(y - grow)),
                        size_px(w + 2. * grow, h + 2. * grow),
                    ),
                    c.warning.opacity(left),
                    BorderStyle::Solid,
                )
                .corner_radii(wpx(RADIUS * z + grow))
                .border_widths(wpx(2.)),
            );
            quads += 1;
        }
        let dashed = matches!(n.kind, Kind::More | Kind::Notice);
        window.paint_quad(q(
            b,
            fill_c.opacity(fade),
            rad,
            border_c.opacity(fade),
            wpx(border_w),
            if dashed {
                BorderStyle::Dashed
            } else {
                BorderStyle::Solid
            },
        ));
        quads += 1;
        // The kind stripe (or the metric's colour).
        if !dashed {
            let tone = self.node_tone(v, c);
            let sw = (STRIPE * z).max(1.);
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(wpx(x + border_w), wpx(y + border_w)),
                        size_px(sw, h - 2. * border_w),
                    ),
                    tone.opacity(fade),
                )
                .corner_radii(Corners {
                    top_left: rad,
                    bottom_left: rad,
                    top_right: Pixels::ZERO,
                    bottom_right: Pixels::ZERO,
                }),
            );
            quads += 1;
        }
        // Status dot (processes only).
        if matches!(n.kind, Kind::Worker | Kind::Supervisor) && n.pid.is_some()
            || n.state == ChildState::Exited
        {
            let dc = match n.state {
                ChildState::Running => c.success,
                ChildState::Restarting => c.warning,
                ChildState::NotRunning => c.subtle,
                ChildState::Exited => c.danger,
            };
            let d = DOT_R * z;
            let (dx, dy) = (
                x + w - PAD * z - 2. * d,
                y + LABEL_TOP * z + (LABEL_LH * z - 2. * d) / 2.,
            );
            window.paint_quad(
                fill(
                    Bounds::new(point(wpx(dx), wpx(dy)), size_px(2. * d, 2. * d)),
                    dc,
                )
                .corner_radii(wpx(d)),
            );
            quads += 1;
        }
        // A group's activity strip.
        if n.group
            && n.strip != STRIP_NONE
            && let Some(strip) = self.model.strips.get(n.strip as usize)
        {
            let sx = x + (PAD + STRIPE) * z;
            let sw = w - (2. * PAD + STRIPE) * z;
            let cell = sw / STRIP as f32;
            let sy = y + h - (STRIP_H + 4.) * z;
            for (i, s) in strip.iter().enumerate() {
                let col = match s {
                    0 => c.success.opacity(STRIP_OK),
                    1 => c.warning.opacity(STRIP_OK),
                    2 => c.warning,
                    3 => c.danger,
                    _ => c.chip,
                };
                window.paint_quad(fill(
                    Bounds::new(
                        point(wpx(sx + i as f32 * cell), wpx(sy)),
                        size_px((cell - z).max(0.5), STRIP_H * z),
                    ),
                    col,
                ));
                quads += 1;
            }
        }
        // Text.
        if z >= TEXT_ZOOM {
            let ls = size_step(LABEL_PX * z);
            let ds = size_step(DETAIL_PX * z);
            let bs = size_step(BADGE_PX * z);
            let tx = x + (STRIPE + PAD) * z;
            let label_y = if dashed {
                y + (h - LABEL_LH * z) / 2.
            } else {
                y + LABEL_TOP * z
            };
            if let Some(l) = self.paint.lines.get(&(n.key, Slot::Label, ls)) {
                let _ = l.line.paint(
                    point(wpx(tx), wpx(label_y)),
                    wpx(LABEL_LH * z),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                texts += 1;
            }
            if !dashed
                && !(n.group && n.strip != STRIP_NONE && z < 0.8)
                && let Some(l) = self.paint.lines.get(&(n.key, Slot::Detail, ds))
            {
                let dy = if n.group {
                    y + DETAIL_TOP * z - 2. * z
                } else {
                    y + DETAIL_TOP * z
                };
                let _ = l.line.paint(
                    point(wpx(tx), wpx(dy)),
                    wpx(DETAIL_LH * z),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                texts += 1;
            }
            // Restarts: a pill on the top edge.
            if n.restarts > 0
                && let Some(l) = self.paint.lines.get(&(n.key, Slot::Restarts, bs))
            {
                let bw = f32::from(l.line.width()) + 10. * z;
                let bh = BADGE_H * z;
                let bx = x + w - bw - PAD * z;
                let by = y - bh / 2.;
                window.paint_quad(q(
                    Bounds::new(point(wpx(bx), wpx(by)), size_px(bw, bh)),
                    Palette::over(c.warning_tint, c.raised),
                    wpx(bh / 2.),
                    c.warning,
                    wpx(1.),
                    BorderStyle::Solid,
                ));
                let _ = l.line.paint(
                    point(wpx(bx + 5. * z), wpx(by)),
                    wpx(bh),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                quads += 1;
                texts += 1;
            }
            // Hidden children: a chip past the card's outer edge.
            if hidden_children(n) > 0
                && let Some(l) = self.paint.lines.get(&(n.key, Slot::Hidden, bs))
            {
                let bw = f32::from(l.line.width()) + 10. * z;
                let bh = BADGE_H * z;
                let (bx, by) = match self.shown.orientation {
                    Orientation::LeftToRight => (x + w + 6. * z, y + (h - bh) / 2.),
                    Orientation::TopDown => (x + (w - bw) / 2., y + h + 6. * z),
                };
                window.paint_quad(q(
                    Bounds::new(point(wpx(bx), wpx(by)), size_px(bw, bh)),
                    c.raised,
                    wpx(bh / 2.),
                    c.border_strong,
                    wpx(1.),
                    BorderStyle::Solid,
                ));
                let _ = l.line.paint(
                    point(wpx(bx + 5. * z), wpx(by)),
                    wpx(bh),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                quads += 1;
                texts += 1;
            }
        }
        if !lit && !selected {
            window.paint_quad(fill(b, c.bg.opacity(DIM_SCRIM)).corner_radii(rad));
            quads += 1;
        }
        (quads, texts)
    }

    fn paint_overlay(
        &self,
        c: &Colors,
        scr: &impl Fn(Pt) -> Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> (u32, u32) {
        let mut quads = 0;
        let mut texts = 0;
        let z = self.cam.zoom;
        let n = self.model.len();
        let center = |t: Target| -> Option<Pt> {
            match t {
                Target::Node(v) if (v as usize) < n => Some(self.shown.center(v)),
                Target::Satellite(i) => self.overlay.satellites.get(i as usize).map(|s| s.at),
                _ => None,
            }
        };
        let mut drawn = 0;
        for e in &self.overlay.edges {
            if drawn == OVERLAY_DRAWN {
                break;
            }
            if (e.from as usize) >= n {
                continue;
            }
            let (Some(a), Some(b)) = (Some(self.shown.center(e.from)), center(e.to)) else {
                continue;
            };
            let col = if e.monitor { c.warning } else { c.accent };
            let (sa, sb) = (scr(a), scr(b));
            // A gentle arc so links and monitors between the same pair stay apart.
            let (mx, my) = (
                (f32::from(sa.x) + f32::from(sb.x)) / 2.,
                (f32::from(sa.y) + f32::from(sb.y)) / 2.,
            );
            let (dx, dy) = (
                f32::from(sb.x) - f32::from(sa.x),
                f32::from(sb.y) - f32::from(sa.y),
            );
            let bend = if e.monitor { 0.18 } else { -0.12 };
            let ctrl = point(wpx(mx - dy * bend), wpx(my + dx * bend));
            // Culled like the cards: a curve stays inside the box of its three points, so
            // an edge whose box misses the canvas is not built (a whole subtree's overlay
            // can hold thousands; ADR 0936).
            let xs = [sa.x, sb.x, ctrl.x].map(f32::from);
            let ys = [sa.y, sb.y, ctrl.y].map(f32::from);
            let (x0, x1) = (xs[0].min(xs[1]).min(xs[2]), xs[0].max(xs[1]).max(xs[2]));
            let (y0, y1) = (ys[0].min(ys[1]).min(ys[2]), ys[0].max(ys[1]).max(ys[2]));
            let view = self.paint.bounds;
            if x1 < f32::from(view.left())
                || x0 > f32::from(view.right())
                || y1 < f32::from(view.top())
                || y0 > f32::from(view.bottom())
            {
                continue;
            }
            // Only the part near the canvas is stroked (a far end can be tens of thousands
            // of pixels away when zoomed in).
            let pt = |p: Point<Pixels>| Pt {
                x: f32::from(p.x),
                y: f32::from(p.y),
            };
            let grown = Rect {
                x: f32::from(view.left()) - 4.,
                y: f32::from(view.top()) - 4.,
                w: f32::from(view.size.width) + 8.,
                h: f32::from(view.size.height) + 8.,
            };
            let Some((a, k, b)) = scene::clip_quad(pt(sa), pt(ctrl), pt(sb), grown) else {
                continue;
            };
            let mut path = PathBuilder::stroke(wpx(if e.monitor { 1.5 } else { 2. }));
            path.move_to(point(wpx(a.x), wpx(a.y)));
            path.curve_to(point(wpx(b.x), wpx(b.y)), point(wpx(k.x), wpx(k.y)));
            if let Ok(p) = path.build() {
                window.paint_path(p, col);
            }
            quads += 1;
            drawn += 1;
        }
        for (i, s) in self.overlay.satellites.iter().enumerate() {
            let p = scr(Pt {
                x: s.at.x - SAT_W / 2.,
                y: s.at.y - SAT_H / 2.,
            });
            let b = Bounds::new(p, size_px(SAT_W * z, SAT_H * z));
            window.paint_quad(q(
                b,
                c.raised,
                wpx(SAT_H * z / 2.),
                c.accent,
                wpx(1.),
                BorderStyle::Dashed,
            ));
            quads += 1;
            if z >= TEXT_ZOOM {
                let key = 0x5A7E_0000_0000_0000 ^ (i as u64);
                if let Some(l) =
                    self.paint
                        .lines
                        .get(&(key, Slot::Detail, size_step(DETAIL_PX * z)))
                {
                    let tw = f32::from(l.line.width());
                    let _ = l.line.paint(
                        point(p.x + wpx((SAT_W * z - tw) / 2.), p.y),
                        wpx(SAT_H * z),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    texts += 1;
                }
            }
        }
        (quads, texts)
    }

    fn paint_minimap(&mut self, c: &Colors, window: &mut Window) -> u32 {
        let bw = f32::from(self.paint.bounds.size.width);
        let bh = f32::from(self.paint.bounds.size.height);
        let o = self.paint.bounds.origin;
        let b = self.shown.bounds;
        // Only when the graph does not fit the view.
        let view = self.cam.visible(Pt { x: bw, y: bh });
        let fits = view.x <= b.x
            && view.y <= b.y
            && view.x + view.w >= b.x + b.w
            && view.y + view.h >= b.y + b.h;
        if fits || self.model.len() <= 1 || bw < 2. * MM_W || bh < 2. * MM_H {
            self.paint.mm.rect = None;
            return 0;
        }
        // Out of the way of the cards in view (ADR 1169); the legend has the top left.
        let size = Pt { x: bw, y: bh };
        let mm = Pt { x: MM_W, y: MM_H };
        let legend = self.metric != super::Metric::None;
        self.paint.mm.corner = minimap_corner(
            &self.shown,
            &self.cam,
            &self.paint.vis.cards,
            size,
            mm,
            MM_MARGIN,
            MM_FOOTER_CLEAR,
            [true, true, true, !legend],
            self.paint.mm.corner,
        );
        let r = self
            .paint
            .mm
            .corner
            .rect(size, mm, MM_MARGIN, MM_FOOTER_CLEAR);
        self.paint.mm.rect = Some(r);
        let at = |x: f32, y: f32| point(o.x + wpx(x), o.y + wpx(y));
        window.paint_quad(q(
            Bounds::new(at(r.x, r.y), size_px(r.w, r.h)),
            c.panel.opacity(MM_ALPHA),
            wpx(RADIUS),
            c.border_strong,
            wpx(1.),
            BorderStyle::Solid,
        ));
        let mut quads = 1;
        let tones = [c.subtle, c.accent, c.info, c.danger];
        for &(p, t) in &self.paint.mm.dots {
            window.paint_quad(fill(
                Bounds::new(
                    at(r.x + p.x - MM_DOT / 2., r.y + p.y - MM_DOT / 2.),
                    size_px(MM_DOT, MM_DOT),
                ),
                tones[t as usize & 3],
            ));
            quads += 1;
        }
        // The view.
        let s = self.paint.mm.scale;
        let mo = self.paint.mm.origin;
        let vx = ((view.x - mo.x) * s + MM_PAD).clamp(0., MM_W);
        let vy = ((view.y - mo.y) * s + MM_PAD).clamp(0., MM_H);
        let vx2 = ((view.x + view.w - mo.x) * s + MM_PAD).clamp(0., MM_W);
        let vy2 = ((view.y + view.h - mo.y) * s + MM_PAD).clamp(0., MM_H);
        if vx2 > vx && vy2 > vy {
            window.paint_quad(q(
                Bounds::new(at(r.x + vx, r.y + vy), size_px(vx2 - vx, vy2 - vy)),
                c.accent.opacity(MM_VIEW_FILL),
                wpx(2.),
                c.accent,
                wpx(1.),
                BorderStyle::Solid,
            ));
            quads += 1;
        }
        quads
    }

    /// Accessibility nodes for the cards in view (called from the element).
    pub fn a11y_children(&self, out: &mut Vec<(u64, Node, bool)>) {
        let o = self.paint.bounds.origin;
        let z = self.cam.zoom;
        let n = self.model.len();
        for (pos, &v) in self.paint.a11y.iter().enumerate() {
            if (v as usize) >= n || (v as usize) >= self.shown.x.len() {
                continue;
            }
            let g = &self.model.nodes[v as usize];
            let mut node = Node::new(Role::TreeItem);
            let mut label = String::with_capacity(g.label.len() + g.detail.len() + 24);
            label.push_str(&g.label);
            if !g.detail.is_empty() {
                label.push_str(", ");
                label.push_str(&g.detail);
            }
            match g.state {
                ChildState::Exited => label.push_str(", exited"),
                ChildState::Restarting => label.push_str(", restarting"),
                _ => {}
            }
            if g.restarts > 0 {
                label.push_str(&format!(", restarted {} times", g.restarts));
            }
            node.set_label(label);
            node.set_level(usize::from(g.depth));
            node.set_position_in_set(pos + 1);
            if matches!(g.kind, Kind::Supervisor | Kind::App) {
                node.set_expanded(!g.collapsed && !g.unfetched);
            }
            if self.sel == Some(v) {
                node.set_selected(true);
            }
            let s = self.cam.to_screen(Pt {
                x: self.shown.x[v as usize],
                y: self.shown.y[v as usize],
            });
            let (x0, y0) = (
                f64::from(f32::from(o.x) + s.x),
                f64::from(f32::from(o.y) + s.y),
            );
            node.set_bounds(gpui_kit::accesskit::Rect {
                x0,
                y0,
                x1: x0 + f64::from(CARD_W * z),
                y1: y0 + f64::from(CARD_H * z),
            });
            out.push((g.key, node, self.sel == Some(v)));
        }
    }
}

const HEAT_TINT: f32 = 0.32;
/// How much of the flash colour a restarted card starts with, and that colour: amber
/// over the card colour (an opaque colour, so a selected card goes amber, not grey).
const FLASH_TINT: f32 = 0.9;
const FLASH_AMBER: f32 = 0.35;
const STRIP_OK: f32 = 0.55;
const MM_ALPHA: f32 = 0.94;
const MM_VIEW_FILL: f32 = 0.12;

/// `quad` with its arguments in drawing order: fill, radius, border colour, border width.
fn q(
    b: Bounds<Pixels>,
    fill: Hsla,
    radius: Pixels,
    border: Hsla,
    width: Pixels,
    style: BorderStyle,
) -> PaintQuad {
    quad(b, radius, fill, width, border, style)
}

fn size_px(w: f32, h: f32) -> Size<Pixels> {
    size(wpx(w), wpx(h))
}

fn hline(window: &mut Window, x0: f32, x1: f32, y: f32, h: f32, c: Hsla) {
    let (a, b) = (x0.min(x1), x0.max(x1));
    window.paint_quad(fill(
        Bounds::new(
            point(wpx(a - h), wpx(y - h)),
            size_px(b - a + 2. * h, 2. * h),
        ),
        c,
    ));
}

fn vline(window: &mut Window, x: f32, y0: f32, y1: f32, h: f32, c: Hsla) {
    let (a, b) = (y0.min(y1), y0.max(y1));
    window.paint_quad(fill(
        Bounds::new(
            point(wpx(x - h), wpx(a - h)),
            size_px(2. * h, b - a + 2. * h),
        ),
        c,
    ));
}

/// Children a supervisor has that the graph does not show (collapsed, a closed group,
/// not fetched).
pub fn hidden_children(n: &super::model::GNode) -> u64 {
    if !matches!(n.kind, Kind::Supervisor | Kind::App) {
        return 0;
    }
    if n.unfetched {
        return 1;
    }
    if n.collapsed {
        return u64::from(n.listed).max(n.total).max(1);
    }
    0
}
