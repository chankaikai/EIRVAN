//! The guide manual as a glass book: cover, contents, chapter pages
//! with protruding bookmark tabs, curling page turns and a real
//! recorded page-turn sound (`eirvan-audio`, CC0 sample). Content
//! and pagination live in `eirvan-guide`; this module only renders
//! and turns pages. GPUI has no backdrop blur or 3D transforms, so
//! the glass is translucent layering and the turn is a 2D leaf
//! whose width follows |cos| around the spine, self-drawn with
//! `canvas`/`PathBuilder` (like `fan_glass`): a bending free edge,
//! curl highlight and fold shadow bands, a lifting page corner,
//! and a shadow cast on the page underneath. Dragging a page
//! corner curls it under the pointer in real time; releasing past
//! halfway completes the turn, before that the corner rebounds.
//! Click and keyboard turns run the same curl animation. It is an
//! approximation of paper, not a claim of real paper physics, and
//! stays glassy/modern rather than retro.

use super::*;
use eirvan_guide::BookPage;
use eirvan_i18n::{t, tf};
use gpui::{Animation, Bounds, Hsla, PathBuilder, Pixels, Point, point, relative};

const TURN_MS: u64 = 560;
const REBOUND_MS: u64 = 240;
/// Drag progress (fraction of a page width) past which releasing
/// completes the turn instead of rebounding.
const DRAG_COMPLETE: f32 = 0.5;
/// Below this progress a press-release still counts as a click.
const DRAG_CLICK: f32 = 0.05;

/// Transient curl state that has no home in `EditorView`'s fields:
/// live drag progress, the start progress a completed drag hands
/// to the turn animation, and a rebounding corner. Only one
/// pointer drags at a time, and the drag overlay only renders in
/// the window whose `guide_drag` is set, so module-local state is
/// enough; a rebound flap may briefly show in another window that
/// also has the guide open (cosmetic, 240 ms).
#[derive(Clone, Copy)]
struct CurlState {
    drag_progress: f32,
    drag_dir: i32,
    drag_cancelled: bool,
    pending_start: f32,
    turn_start: Option<(u64, f32)>,
    rebound: Option<(u64, f32, i32)>,
    rebound_seq: u64,
}

impl CurlState {
    const EMPTY: Self = Self {
        drag_progress: 0.,
        drag_dir: 0,
        drag_cancelled: false,
        pending_start: 0.,
        turn_start: None,
        rebound: None,
        rebound_seq: 0,
    };
}

thread_local! {
    static GUIDE_CURL: std::cell::RefCell<CurlState> =
        const { std::cell::RefCell::new(CurlState::EMPTY) };
}

fn curl_state() -> CurlState {
    GUIDE_CURL.with(|state| *state.borrow())
}

fn curl_update(update: impl FnOnce(&mut CurlState)) {
    GUIDE_CURL.with(|state| update(&mut state.borrow_mut()));
}

/// Leaf geometry at turn progress `p` (0 = flat on the starting
/// side, 1 = landed), as fractions of the book width:
/// `(left, width, spine, page_width)`. The free edge follows
/// `spine + dir * page_width * cos(pi * p)` around the spine;
/// single-page mode flips around the outer edge it leaves from.
fn leaf_geometry(p: f32, dir: i32, single: bool) -> (f32, f32, f32, f32) {
    let (spine, page_width) = if single {
        (if dir > 0 { 0. } else { 1. }, 1.)
    } else {
        (0.5, 0.5)
    };
    let free = spine + dir as f32 * page_width * (std::f32::consts::PI * p).cos();
    (spine.min(free), (free - spine).abs(), spine, page_width)
}

/// What releasing a page drag does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DragRelease {
    /// Turn in this direction (dragged past halfway, or a
    /// decisive flick/click by side).
    Turn(i32),
    /// Corner springs back, page stays.
    Rebound,
    /// Vertical scroll or cancelled drag: nothing.
    Ignore,
}

fn drag_release(
    progress: f32,
    drag_dir: i32,
    delta_x: f32,
    delta_y: f32,
    right_side: bool,
    cancelled: bool,
) -> DragRelease {
    if cancelled || (delta_y.abs() > 14. && progress < DRAG_CLICK) {
        return DragRelease::Ignore;
    }
    if progress >= DRAG_COMPLETE {
        return DragRelease::Turn(drag_dir);
    }
    if progress >= DRAG_CLICK {
        return DragRelease::Rebound;
    }
    // Click (or a flick against the curl direction): turn by
    // flick direction, else by the side that was clicked.
    if delta_x < -48. {
        DragRelease::Turn(1)
    } else if delta_x > 48. {
        DragRelease::Turn(-1)
    } else {
        DragRelease::Turn(if right_side { 1 } else { -1 })
    }
}

/// Colours for the self-drawn curl, taken from the active theme so
/// the book re-themes with the rest of the UI.
#[derive(Clone, Copy)]
struct CurlColors {
    sheet: Hsla,
    back: Hsla,
    border: Hsla,
    shadow: Hsla,
    highlight: Hsla,
}

impl CurlColors {
    fn from_theme(cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            sheet: theme.popover,
            back: theme.muted,
            border: theme.border,
            shadow: theme.foreground,
            highlight: Hsla::from(rgb(0xffffff)),
        }
    }
}

fn alpha(color: Hsla, factor: f32) -> Hsla {
    color.opacity(factor.clamp(0., 1.))
}

fn paint_polygon(
    window: &mut gpui::Window,
    points: &[Point<Pixels>],
    color: impl Into<gpui::Background>,
) {
    let mut builder = PathBuilder::fill();
    builder.add_polygon(points, true);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn stroke_polyline(window: &mut gpui::Window, points: &[Point<Pixels>], width: f32, color: Hsla) {
    let mut builder = PathBuilder::stroke(px(width));
    builder.add_polygon(points, false);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Quadratic-bezier samples from `a` through control `c` to `b`.
fn bezier(a: (f32, f32), c: (f32, f32), b: (f32, f32), steps: usize) -> Vec<Point<Pixels>> {
    (0..=steps)
        .map(|step| {
            let t = step as f32 / steps as f32;
            let u = 1. - t;
            point(
                px(u * u * a.0 + 2. * u * t * c.0 + t * t * b.0),
                px(u * u * a.1 + 2. * u * t * c.1 + t * t * b.1),
            )
        })
        .collect()
}

/// Paints the curl shading for a turning leaf at progress `p` over
/// the whole book bounds: cast shadow on the revealed page, glass
/// tint (stronger on the leaf's back side), spine crease, bending
/// free edge with curl highlight band, and the lifting bottom
/// corner. `fade` scales every alpha as the leaf lands.
fn paint_turn_curl(
    window: &mut gpui::Window,
    bounds: Bounds<Pixels>,
    p: f32,
    dir: i32,
    single: bool,
    colors: CurlColors,
    fade: f32,
) {
    let (x0, y0) = (bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
    let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    let (_, _, spine_rel, page_rel) = leaf_geometry(p, dir, single);
    let page_w = page_rel * w;
    let spine_x = x0 + spine_rel * w;
    let free_x = spine_x + dir as f32 * page_w * (std::f32::consts::PI * p).cos();
    let bend = (std::f32::consts::PI * p).sin().max(0.);
    // Sign from spine toward the leaf body.
    let side = if free_x >= spine_x { 1. } else { -1. };
    let bulge = page_w * 0.04 * bend;
    let sag = (h * 0.018).min(16.) * bend;

    // Bending free edge: corners lead, the middle lags behind.
    let free_curve: Vec<Point<Pixels>> = (0..=16)
        .map(|step| {
            let t = step as f32 / 16.;
            point(
                px(free_x + dir as f32 * bulge * (std::f32::consts::PI * t).sin()),
                px(y0 + h * t),
            )
        })
        .collect();
    let shifted = |points: &[Point<Pixels>], dx: f32| -> Vec<Point<Pixels>> {
        points.iter().map(|pt| point(pt.x + px(dx), pt.y)).collect()
    };

    // Shadow cast onto the revealed page beside the free edge
    // （指南页影）, in soft stacked bands fading outward. The
    // band widens and deepens with the bend so the leaf reads
    // as lifted paper, not a flat overlay; a narrow contact
    // shadow hugs the free edge itself.
    let band = page_w * 0.055 * bend + 2.;
    for index in 0..6 {
        let inner = shifted(&free_curve, dir as f32 * band * index as f32);
        let outer = shifted(&free_curve, dir as f32 * band * (index + 1) as f32);
        let mut polygon = inner;
        polygon.extend(outer.iter().rev());
        paint_polygon(
            window,
            &polygon,
            alpha(
                colors.shadow,
                (0.17 - 0.024 * index as f32).max(0.) * bend * fade,
            ),
        );
    }
    let contact_inner = shifted(&free_curve, dir as f32 * 1.5);
    let contact_outer = shifted(&free_curve, dir as f32 * (3. + 5. * bend));
    let mut contact = contact_inner;
    contact.extend(contact_outer.iter().rev());
    paint_polygon(window, &contact, alpha(colors.shadow, 0.20 * bend * fade));

    // Leaf silhouette: sagging top/bottom edges into the free
    // curve, back along the spine.
    let mut silhouette: Vec<Point<Pixels>> = (0..=8)
        .map(|step| {
            let s = step as f32 / 8.;
            point(
                px(spine_x + (free_x - spine_x) * s),
                px(y0 + sag * (std::f32::consts::PI * s).sin()),
            )
        })
        .collect();
    silhouette.extend(free_curve.iter().copied());
    silhouette.extend((0..=8).rev().map(|step| {
        let s = step as f32 / 8.;
        point(
            px(spine_x + (free_x - spine_x) * s),
            px(y0 + h - sag * (std::f32::consts::PI * s).sin()),
        )
    }));
    // Glass tint; the back side (past halfway) reads more opaque
    // and muted, like the reverse of a glass sheet.
    let back_side = p > 0.5;
    paint_polygon(
        window,
        &silhouette,
        alpha(
            if back_side { colors.back } else { colors.sheet },
            (if back_side { 0.34 } else { 0.10 }) * fade,
        ),
    );

    // Spine crease shadow band.
    let crease_w = page_w * 0.10;
    let crease = vec![
        point(px(spine_x), px(y0)),
        point(px(spine_x + side * crease_w), px(y0 + sag * 0.4)),
        point(px(spine_x + side * crease_w), px(y0 + h - sag * 0.4)),
        point(px(spine_x), px(y0 + h)),
    ];
    paint_polygon(
        window,
        &crease,
        linear_gradient(
            if side > 0. { 90. } else { 270. },
            linear_color_stop(alpha(colors.shadow, 0.20 * bend * fade), 0.),
            linear_color_stop(alpha(colors.shadow, 0.), 1.),
        ),
    );

    // Curl band along the free edge: bright highlight at the fold
    // of the curl, shading down toward the spine, then a soft
    // inner shadow where the bend flattens out.
    let curl_w = page_w * (0.05 + 0.13 * bend);
    let curl_inner = shifted(&free_curve, -side * curl_w);
    let mut curl_band = free_curve.clone();
    curl_band.extend(curl_inner.iter().rev());
    paint_polygon(
        window,
        &curl_band,
        linear_gradient(
            if side > 0. { 270. } else { 90. },
            linear_color_stop(alpha(colors.highlight, 0.40 * bend * fade), 0.),
            linear_color_stop(alpha(colors.highlight, 0.), 1.),
        ),
    );
    let shade_inner = shifted(&free_curve, -side * curl_w * 1.9);
    let mut shade_band = curl_inner;
    shade_band.extend(shade_inner.iter().rev());
    paint_polygon(
        window,
        &shade_band,
        linear_gradient(
            if side > 0. { 270. } else { 90. },
            linear_color_stop(alpha(colors.shadow, 0.), 0.),
            linear_color_stop(alpha(colors.shadow, 0.13 * bend * fade), 0.55),
        ),
    );

    // Lifting bottom corner: a small dog-ear flap whose fold line
    // catches the light.
    let corner = page_w * (0.06 + 0.20 * bend);
    let flap_tip = (free_x - side * corner * 0.58, y0 + h - corner * 0.62);
    let flap = vec![
        point(px(free_x), px(y0 + h)),
        point(px(free_x - side * corner), px(y0 + h - corner * 0.10)),
        point(px(flap_tip.0), px(flap_tip.1)),
        point(px(free_x), px(y0 + h - corner)),
    ];
    paint_polygon(
        window,
        &flap,
        linear_gradient(
            if side > 0. { 225. } else { 135. },
            linear_color_stop(alpha(colors.highlight, 0.45 * fade), 0.),
            linear_color_stop(alpha(colors.back, 0.55 * fade), 1.),
        ),
    );
    stroke_polyline(
        window,
        &[
            point(px(free_x - side * corner), px(y0 + h - corner * 0.10)),
            point(px(flap_tip.0), px(flap_tip.1)),
            point(px(free_x), px(y0 + h - corner)),
        ],
        1.2,
        alpha(colors.border, 0.6 * fade),
    );

    // Free edge itself: hairline plus a highlight just inside it.
    stroke_polyline(
        window,
        &shifted(&free_curve, -side * 2.),
        2.,
        alpha(colors.highlight, 0.35 * bend * fade),
    );
    stroke_polyline(window, &free_curve, 1.4, alpha(colors.border, 0.55 * fade));
}

/// Paints a dragged (or rebounding) page corner at progress `p`:
/// the fold line tracks the pointer, the flap shows the page's
/// back with a lit fold, and a shadow band falls on the page
/// beside the fold. The page underneath is not revealed yet —
/// that happens when the turn completes past halfway.
fn paint_drag_curl(
    window: &mut gpui::Window,
    bounds: Bounds<Pixels>,
    p: f32,
    dir: i32,
    single: bool,
    cover: bool,
    colors: CurlColors,
) {
    let (x0, y0) = (bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
    let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    // Page rect: the closed cover is centered at 46% width.
    let (spine_rel, page_rel) = if cover {
        (0.27, 0.46)
    } else if single {
        (if dir > 0 { 0. } else { 1. }, 1.)
    } else {
        (0.5, 0.5)
    };
    let page_w = page_rel * w;
    let spine_x = x0 + spine_rel * w;
    let outer_x = spine_x + dir as f32 * page_w;
    let y1 = y0 + h;
    let strength = (p * 6.).clamp(0., 1.);

    let fold_w = (page_w * (0.10 + 0.80 * p)).min(page_w * 0.92);
    let fold_bottom = (outer_x - dir as f32 * fold_w, y1);
    let fold_outer = (outer_x, (y1 - fold_w * 0.72).max(y0 + 48.));
    let fold_curve = bezier(
        fold_bottom,
        (
            (fold_bottom.0 + fold_outer.0) / 2. - dir as f32 * fold_w * 0.05,
            (fold_bottom.1 + fold_outer.1) / 2. + fold_w * 0.05,
        ),
        fold_outer,
        14,
    );

    // Lift shading along the outer edge above the flap.
    let lift_w = page_w * 0.06 * p + 2.;
    let lift = vec![
        point(px(outer_x), px(y0)),
        point(px(outer_x - dir as f32 * lift_w), px(y0)),
        point(px(outer_x - dir as f32 * lift_w), px(fold_outer.1)),
        point(px(outer_x), px(fold_outer.1)),
    ];
    paint_polygon(
        window,
        &lift,
        linear_gradient(
            if dir > 0 { 270. } else { 90. },
            linear_color_stop(alpha(colors.shadow, 0.16 * p * strength), 0.),
            linear_color_stop(alpha(colors.shadow, 0.), 1.),
        ),
    );

    // Shadow bands on the page beside the fold, toward the spine.
    for index in 0..3 {
        let offset = |pt: &Point<Pixels>, amount: f32| {
            point(pt.x - px(dir as f32 * amount), pt.y - px(amount * 0.35))
        };
        let band_w = fold_w * 0.10 + 3.;
        let inner: Vec<Point<Pixels>> = fold_curve
            .iter()
            .map(|pt| offset(pt, band_w * index as f32))
            .collect();
        let outer: Vec<Point<Pixels>> = fold_curve
            .iter()
            .map(|pt| offset(pt, band_w * (index + 1) as f32))
            .collect();
        let mut polygon = inner;
        polygon.extend(outer.iter().rev());
        paint_polygon(
            window,
            &polygon,
            alpha(colors.shadow, (0.17 - 0.045 * index as f32) * strength),
        );
    }

    // The flap: page back, tip pulled diagonally toward the spine.
    let tip = (outer_x - dir as f32 * fold_w * 0.54, y1 - fold_w * 0.54);
    let mut flap = fold_curve.clone();
    flap.extend(bezier(
        fold_outer,
        (
            (fold_outer.0 + tip.0) / 2. + dir as f32 * fold_w * 0.08,
            (fold_outer.1 + tip.1) / 2. - fold_w * 0.04,
        ),
        tip,
        8,
    ));
    flap.extend(bezier(
        tip,
        (
            (tip.0 + fold_bottom.0) / 2. - dir as f32 * fold_w * 0.04,
            (tip.1 + fold_bottom.1) / 2. + fold_w * 0.08,
        ),
        fold_bottom,
        8,
    ));
    paint_polygon(
        window,
        &flap,
        linear_gradient(
            if dir > 0 { 225. } else { 135. },
            linear_color_stop(alpha(colors.highlight, 0.55 * strength), 0.),
            linear_color_stop(alpha(colors.back, 0.92 * strength), 0.55),
        ),
    );
    // Lit fold line, with the sheet hairline just inside it.
    stroke_polyline(
        window,
        &fold_curve,
        2.2,
        alpha(colors.highlight, 0.55 * strength),
    );
    stroke_polyline(
        window,
        &fold_curve,
        1.,
        alpha(colors.border, 0.45 * strength),
    );
}

/// Canvas element painting the turning-leaf curl at progress `p`.
fn turn_curl_canvas(
    p: f32,
    dir: i32,
    single: bool,
    colors: CurlColors,
    fade: f32,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint_turn_curl(window, bounds, p, dir, single, colors, fade),
    )
    .absolute()
    .inset_0()
}

/// Canvas element painting the dragged/rebounding corner curl.
fn drag_curl_canvas(
    p: f32,
    dir: i32,
    single: bool,
    cover: bool,
    colors: CurlColors,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint_drag_curl(window, bounds, p, dir, single, cover, colors),
    )
    .absolute()
    .inset_0()
}

/// Bookmark chapter colours come from the active theme's chart
/// tokens, so the book re-themes with the rest of the UI.
fn category_color(category: &str, cx: &App) -> gpui::Hsla {
    let theme = cx.theme();
    match category {
        "入门" => theme.chart_1,
        "编辑" => theme.chart_2,
        "文件与标签" => theme.chart_3,
        "工作区" => theme.chart_4,
        "版本与批注" => theme.chart_5,
        "更新与公告" => theme.info,
        _ => theme.muted_foreground,
    }
}

impl EditorView {
    /// Estimated center-column width, for the single/double page
    /// decision. The dock center is what remains after side bars.
    fn guide_center_w(&self) -> f32 {
        let mut width = self.viewport_w - 96.;
        if self.left_desired && self.viewport_w >= 760. {
            width -= LEFT_WIDTH + 8.;
        }
        if self.right_desired && self.viewport_w >= 980. {
            width -= RIGHT_WIDTH + 8.;
        }
        width.max(280.)
    }

    fn guide_single(&self) -> bool {
        if self.guide_floating {
            // The floating window's own width decides, clamped to
            // the viewport the same way the overlay renders it.
            let w = self.guide_float_rect[2].min((self.viewport_w - 16.).max(320.));
            return w < 760.;
        }
        self.guide_center_w() < 660.
    }

    /// Floating guide window over the editor: drag the top strip to
    /// move, drag the bottom-right corner to resize, close with the
    /// book's own × or switch back inline with the floating toggle
    /// left of the sound button. Rect persists in settings.
    pub(super) fn floating_guide(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.guide_open || !self.guide_floating {
            return None;
        }
        let [x, y, w, h] = self.guide_float_rect;
        let w = w.min((self.viewport_w - 16.).max(320.));
        let h = h.min((self.viewport_h - 16.).max(300.));
        let x = x.clamp(0., (self.viewport_w - w).max(0.));
        let y = y.clamp(0., (self.viewport_h - h).max(0.));
        Some(
            div()
                .id("guide-floating")
                .occlude()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .rounded(px(design::radius::DIALOG))
                .border_1()
                .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                .bg(cx.theme().popover)
                .shadow_lg()
                .overflow_hidden()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.dispatch(
                            Command::GlassMenuAt(
                                GlassMenuKind::Guide,
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                            ),
                            window,
                            cx,
                        );
                    }),
                )
                .child(
                    v_flex()
                        .size_full()
                        .min_h_0()
                        .child(
                            // Drag strip: move the floating window.
                            div()
                                .id("guide-float-drag")
                                .flex_none()
                                .h(px(28.))
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_move()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t("悬浮手册 · 拖动移动"))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        |this, event: &gpui::MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            window.prevent_default();
                                            this.dispatch(
                                                Command::GuideFloatDragBegin(
                                                    false,
                                                    event.position.x.as_f32(),
                                                    event.position.y.as_f32(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        },
                                    ),
                                ),
                        )
                        .child(div().flex_1().min_h_0().child(self.guide_book(cx))),
                )
                .child(
                    // Resize handle, bottom-right corner.
                    div()
                        .id("guide-float-resize")
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .w(px(22.))
                        .h(px(22.))
                        .cursor_nwse_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                this.dispatch(
                                    Command::GuideFloatDragBegin(
                                        true,
                                        event.position.x.as_f32(),
                                        event.position.y.as_f32(),
                                    ),
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(4.))
                                .bottom(px(4.))
                                .w(px(10.))
                                .h(px(10.))
                                .border_r_2()
                                .border_b_2()
                                .border_color(cx.theme().muted_foreground.opacity(0.7)),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn guide_float_moved(
        &mut self,
        x: f32,
        y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((resize, start_x, start_y, rect)) = self.guide_float_drag else {
            return;
        };
        let dx = x - start_x;
        let dy = y - start_y;
        self.guide_float_rect = if resize {
            [
                rect[0],
                rect[1],
                (rect[2] + dx).clamp(420., 2400.),
                (rect[3] + dy).clamp(360., 1800.),
            ]
        } else {
            [
                (rect[0] + dx).clamp(0., (self.viewport_w - 120.).max(0.)),
                (rect[1] + dy).clamp(0., (self.viewport_h - 60.).max(0.)),
                rect[2],
                rect[3],
            ]
        };
        // Coalesce to one render per frame: notifying per
        // mouse-move rebuilt the whole shell + book per event,
        // which is what made resizing crawl.
        self.queue_drag_frame(window, cx);
    }

    pub(super) fn guide_float_released(&mut self, _cx: &mut Context<Self>) {
        if self.guide_float_drag.take().is_some() {
            let rect = self.guide_float_rect;
            self.shared
                .update_settings(|settings| settings.guide_float_rect = rect);
        }
    }

    pub(super) fn open_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.guide_floating {
            self.leave_settings(cx);
            self.plugin_panel = None;
        }
        self.guide_open = true;
        self.guide_drag = None;
        curl_update(|state| *state = CurlState::EMPTY);
        // Inline, the guide renders inside the document dock
        // panel; with the library panel displayed in the center
        // group it would open invisibly. Reveal it, preserving
        // `folder_active` for the return trip. Floating, it
        // overlays whatever is in front and reveals nothing.
        if !self.guide_floating {
            self.reveal_document_panel(window, cx);
        }
        self.guide_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guide_open = false;
        self.guide_turn = None;
        self.guide_drag = None;
        self.guide_float_drag = None;
        curl_update(|state| *state = CurlState::EMPTY);
        if !self.guide_floating {
            self.restore_surface_after_overlay(window, cx);
            if !self.folder_active {
                self.focus_active_editor(window, cx);
            }
        }
        cx.notify();
    }

    /// Left page of the spread showing `page` in double-page mode.
    /// Cover (0) stands alone; spreads then run (1,2), (3,4), …
    fn guide_spread_left(page: usize) -> usize {
        if page == 0 || page % 2 == 1 {
            page
        } else {
            page - 1
        }
    }

    pub(super) fn guide_step(&mut self, dir: i32, window: &mut Window, cx: &mut Context<Self>) {
        let total = eirvan_guide::book_pages().len();
        let target = if self.guide_single() {
            (self.guide_page as i32 + dir).clamp(0, total.saturating_sub(1) as i32) as usize
        } else if dir > 0 {
            match self.guide_page {
                0 => 1,
                page => (page + 2).min(total.saturating_sub(1)),
            }
        } else {
            match self.guide_page {
                0 | 1 => 0,
                page => page - 2,
            }
        };
        self.guide_turn_to(target, dir, window, cx);
    }

    pub(super) fn guide_jump(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        let total = eirvan_guide::book_pages().len();
        let page = page.min(total.saturating_sub(1));
        let target = if self.guide_single() {
            page
        } else {
            Self::guide_spread_left(page)
        };
        let dir = if target >= self.guide_page { 1 } else { -1 };
        self.guide_turn_to(target, dir, window, cx);
    }

    fn guide_turn_to(
        &mut self,
        target: usize,
        dir: i32,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target == self.guide_page {
            return;
        }
        let total = eirvan_guide::book_pages().len();
        // The leaf carries the page being turned away: the right page
        // going forward, the left page going back (the cover itself
        // when opening/closing it).
        let leaf_page = if dir > 0 {
            if self.guide_single() || self.guide_page == 0 {
                self.guide_page
            } else {
                (self.guide_page + 1).min(total - 1)
            }
        } else {
            self.guide_page
        };
        self.guide_page = target;
        self.guide_turn_seq += 1;
        let id = self.guide_turn_seq;
        self.guide_turn = Some(GuideTurn { id, dir, leaf_page });
        // A completed corner drag hands its progress to the
        // animation so the leaf continues from where the pointer
        // let go; click/keyboard turns start flat.
        let mut start = 0.;
        curl_update(|state| {
            start = state.pending_start.clamp(0., 0.75);
            state.pending_start = 0.;
            state.drag_progress = 0.;
            state.drag_dir = 0;
            state.rebound = None;
            state.turn_start = Some((id, start));
        });
        if self.shared.settings().guide_page_sound {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(id)
                ^ id.wrapping_mul(0x9e37_79b9);
            eirvan_audio::play_page_turn(seed);
        }
        let duration_ms = self
            .motion_duration((TURN_MS as f32 * (1. - start * 0.65)) as u64, cx)
            .as_millis() as u64;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(duration_ms + 40))
                .await;
            this.update(cx, |this, cx| {
                if this.guide_turn.as_ref().is_some_and(|turn| turn.id == id) {
                    this.guide_turn = None;
                    curl_update(|state| {
                        if state.turn_start.is_some_and(|(turn_id, _)| turn_id == id) {
                            state.turn_start = None;
                        }
                    });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Pointer moved while a page corner is held: the curl follows
    /// the pointer in real time. Vertical-dominant movement is
    /// page scrolling and cancels the curl.
    fn guide_drag_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some((start_x, start_y, right_side)) = self.guide_drag else {
            return;
        };
        let (delta_x, delta_y) = (x - start_x, y - start_y);
        let single = self.guide_single();
        // Single-page mode has one sheet: drag direction picks the
        // turn direction. Double-page: the side grabbed decides.
        let dir = if single && delta_x > 6. {
            -1
        } else if right_side {
            1
        } else {
            -1
        };
        let page_w = if single {
            self.guide_center_w()
        } else if self.guide_page == 0 {
            self.guide_center_w() * 0.46
        } else {
            self.guide_center_w() / 2.
        }
        .max(80.);
        let progress = (-dir as f32 * delta_x / page_w).clamp(0., 1.);
        let cancelled =
            delta_y.abs() > 14. && delta_y.abs() > delta_x.abs() * 1.2 && progress < 0.25;
        let before = curl_state();
        curl_update(|state| {
            state.drag_dir = dir;
            state.drag_cancelled = cancelled;
            state.drag_progress = if cancelled { 0. } else { progress };
        });
        if (before.drag_progress - progress).abs() > 0.001 || before.drag_cancelled != cancelled {
            cx.notify();
        }
    }

    /// Pointer released after grabbing a page: past halfway the
    /// turn completes from the drag progress, a shorter drag
    /// rebounds, a click turns by side.
    fn guide_drag_release(&mut self, x: f32, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some((start_x, start_y, right_side)) = self.guide_drag.take() else {
            return;
        };
        let state = curl_state();
        let release = drag_release(
            state.drag_progress,
            if state.drag_dir == 0 {
                if right_side { 1 } else { -1 }
            } else {
                state.drag_dir
            },
            x - start_x,
            y - start_y,
            right_side,
            state.drag_cancelled,
        );
        curl_update(|state| {
            state.drag_progress = 0.;
            state.drag_dir = 0;
            state.drag_cancelled = false;
        });
        match release {
            DragRelease::Turn(dir) => {
                if state.drag_progress >= DRAG_COMPLETE {
                    // Continue the curl from where the pointer
                    // let go (a little behind, so the leaf
                    // visibly takes over from the corner flap).
                    let pending = (state.drag_progress * 0.75).clamp(0.3, 0.72);
                    curl_update(|state| state.pending_start = pending);
                }
                let seq_before = self.guide_turn_seq;
                self.dispatch(
                    if dir > 0 {
                        Command::GuideNext
                    } else {
                        Command::GuidePrev
                    },
                    window,
                    cx,
                );
                if self.guide_turn_seq == seq_before {
                    // At the first/last page, or the guide feature
                    // is switched off: no turn consumed the start.
                    curl_update(|state| state.pending_start = 0.);
                    cx.notify();
                }
            }
            DragRelease::Rebound => {
                let from = state.drag_progress;
                let dir = state.drag_dir;
                let mut seq = 0;
                curl_update(|state| {
                    state.rebound_seq += 1;
                    seq = state.rebound_seq;
                    state.rebound = Some((seq, from, dir));
                });
                let rebound_wait = self.motion_duration(REBOUND_MS, cx) + Duration::from_millis(40);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(rebound_wait).await;
                    this.update(cx, |_, cx| {
                        let mut cleared = false;
                        curl_update(|state| {
                            if state
                                .rebound
                                .is_some_and(|(rebound_seq, _, _)| rebound_seq == seq)
                            {
                                state.rebound = None;
                                cleared = true;
                            }
                        });
                        if cleared {
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
                cx.notify();
            }
            DragRelease::Ignore => cx.notify(),
        }
    }

    fn guide_current_category(&self, pages: &[BookPage]) -> Option<&'static str> {
        // The right page's chapter wins (the page just turned to);
        // fall back to the left page, then the nearest chapter before.
        for index in [self.guide_page + 1, self.guide_page] {
            if let Some(BookPage::Chapter { category, .. }) = pages.get(index) {
                return Some(category);
            }
        }
        pages[..=self.guide_page.min(pages.len() - 1)]
            .iter()
            .rev()
            .find_map(|page| match page {
                BookPage::Chapter { category, .. } => Some(*category),
                _ => None,
            })
    }

    fn guide_entry_block(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entry = &eirvan_guide::ENTRIES[index];
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(8.))
                            .h(px(8.))
                            .rounded_full()
                            .bg(category_color(entry.category, cx)),
                    )
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(
                        if self.feature("multilingual_guide", cx) {
                            entry.localized_title()
                        } else {
                            entry.title
                        },
                    )),
            )
            .child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded(px(design::radius::ROW))
                    .bg(cx.theme().primary.opacity(0.10))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        "在哪里：{}",
                        &[("", entry.localized_location().to_string())],
                    )),
            )
            .child(div().text_sm().child(entry.localized_usage()))
    }

    fn guide_page_content(
        &self,
        page_index: usize,
        pages: &[BookPage],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match &pages[page_index] {
            BookPage::Cover => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .p_6()
                .child(gpui_kit_assets::IconName::BookOpen)
                .child(
                    div()
                        .text_2xl()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child("EIRVAN"),
                )
                .child(div().text_lg().child(t("用户手册")))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("点封面打开 · 点右页往后翻 · 点左页往前翻")),
                )
                .into_any_element(),
            BookPage::Contents => {
                let mut rows: Vec<gpui::AnyElement> = Vec::new();
                for category in eirvan_guide::categories() {
                    let Some(chapter) = eirvan_guide::chapter_page(pages, category) else {
                        continue;
                    };
                    rows.push(
                        div()
                            .id(format!("toc-cat-{category}"))
                            .pt_2()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(category_color(category, cx))
                            .child(tf(
                                "{category}  ·  第 {} 页",
                                &[
                                    ("", (chapter + 1).to_string()),
                                    ("category", t(category).to_string()),
                                ],
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.dispatch(Command::GuideJump(chapter), window, cx);
                                }),
                            )
                            .into_any_element(),
                    );
                    for (index, entry) in eirvan_guide::ENTRIES.iter().enumerate() {
                        if entry.category != category {
                            continue;
                        }
                        let Some(page) = eirvan_guide::entry_page(pages, index) else {
                            continue;
                        };
                        rows.push(
                            h_flex()
                                .id(("toc-entry", index))
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_0p5()
                                .rounded(px(design::radius::ROW))
                                .hover(|style| style.bg(cx.theme().muted.opacity(0.55)))
                                .child(div().flex_1().min_w_0().text_sm().child(
                                    if self.feature("multilingual_guide", cx) {
                                        entry.localized_title()
                                    } else {
                                        entry.title
                                    },
                                ))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("{}", page + 1)),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.dispatch(Command::GuideJump(page), window, cx);
                                    }),
                                )
                                .into_any_element(),
                        );
                    }
                }
                v_flex()
                    .gap_0p5()
                    .child(
                        div()
                            .pb_2()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(t("目录")),
                    )
                    .children(rows)
                    .into_any_element()
            }
            BookPage::Chapter { category, entries } => v_flex()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(category_color(category, cx))
                        .child(t(category)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(eirvan_guide::category_summary(category)),
                )
                .children(
                    entries
                        .iter()
                        .map(|index| self.guide_entry_block(*index, cx).into_any_element()),
                )
                .into_any_element(),
        }
    }

    /// One physical page: glass sheet, scrollable inside, click/drag
    /// turns (right page forward, left page back).
    fn guide_page_sheet(
        &self,
        page_index: usize,
        pages: &[BookPage],
        right_side: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let total = pages.len();
        div()
            .id(("guide-page", page_index))
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(design::radius::DIALOG))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
            .bg(cx.theme().popover)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                    // Grab the page; move/release are handled on
                    // the book root so the curl keeps following
                    // even when the pointer leaves this sheet.
                    this.guide_drag = Some((
                        event.position.x.as_f32(),
                        event.position.y.as_f32(),
                        right_side,
                    ));
                    curl_update(|state| {
                        state.drag_progress = 0.;
                        state.drag_dir = 0;
                        state.drag_cancelled = false;
                        state.rebound = None;
                    });
                }),
            )
            .child(
                v_flex()
                    .id(("guide-page-scroll", page_index))
                    .size_full()
                    .overflow_y_scroll()
                    .p_5()
                    .pb_8()
                    .child(self.guide_page_content(page_index, pages, cx)),
            )
            .child(
                div()
                    .absolute()
                    .bottom_2()
                    .when(right_side, |this| this.right_4())
                    .when(!right_side, |this| this.left_4())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} / {total}", page_index + 1)),
            )
            // Page-corner curl hint at the outer bottom corner: a
            // small lifted flap, bright along its fold.
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .when(right_side, |this| this.right_0().rounded_tl_2xl())
                    .when(!right_side, |this| this.left_0().rounded_tr_2xl())
                    .w(px(36.))
                    .h(px(36.))
                    .border_1()
                    .border_color(cx.theme().border.opacity(design::hairline::ROW))
                    .bg(linear_gradient(
                        if right_side { 225. } else { 135. },
                        linear_color_stop(Hsla::from(rgb(0xffffff)).opacity(0.55), 0.),
                        linear_color_stop(cx.theme().muted.opacity(0.45), 0.6),
                    ))
                    .shadow_sm(),
            )
    }

    /// The turning leaf overlay: the printed leaf (width follows
    /// |cos(pi * progress)| around the spine) plus the self-drawn
    /// curl shading over the whole book — bending free edge, curl
    /// highlight, fold shadow, lifting corner, cast shadow. A
    /// drag-completed turn starts from the drag progress instead
    /// of flat. 2D approximation of a bending page (no 3D
    /// transform in GPUI).
    fn guide_leaf(
        &self,
        pages: &[BookPage],
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let turn = self.guide_turn.as_ref()?;
        let (id, dir, leaf_page) = (turn.id, turn.dir, turn.leaf_page);
        let single = self.guide_single() || self.guide_page == 0 && dir < 0;
        let start = match curl_state().turn_start {
            Some((turn_id, start)) if turn_id == id => start,
            _ => 0.,
        };
        let colors = CurlColors::from_theme(cx);
        let duration_ms = self
            .motion_duration((TURN_MS as f32 * (1. - start * 0.65)) as u64, cx)
            .as_millis() as u64;
        let easing = |t: f32| t * t * (3.0 - 2.0 * t);
        // The printed leaf; its animator only restyles it (the
        // animator is `Fn`, so the content cannot move into it).
        let leaf = div()
            .absolute()
            .top_0()
            .bottom_0()
            .rounded(px(design::radius::DIALOG))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
            .bg(cx.theme().popover)
            .shadow_lg()
            .overflow_hidden()
            .child(
                v_flex()
                    .size_full()
                    .p_5()
                    .child(self.guide_page_content(leaf_page, pages, cx)),
            )
            .with_animation(
                ("guide-turn", id as usize),
                Animation::new(Duration::from_millis(duration_ms)).with_easing(easing),
                move |this, delta| {
                    let p = start + (1. - start) * delta;
                    let (left, width, _, _) = leaf_geometry(p, dir, single);
                    // Fade the leaf out as it lands so the new
                    // spread underneath takes over cleanly.
                    let fade = if p > 0.82 {
                        (1.0 - (p - 0.82) / 0.18).clamp(0., 1.)
                    } else {
                        1.0
                    };
                    this.left(relative(left))
                        .w(relative(width.max(0.001)))
                        .opacity(fade)
                },
            );
        // Curl shading over the whole book, on a twin animation
        // with the same duration/easing so it tracks the leaf.
        let curl = div().absolute().inset_0().with_animation(
            ("guide-turn-curl", id as usize),
            Animation::new(Duration::from_millis(duration_ms)).with_easing(easing),
            move |this, delta| {
                let p = start + (1. - start) * delta;
                let fade = if p > 0.82 {
                    (1.0 - (p - 0.82) / 0.18).clamp(0., 1.)
                } else {
                    1.0
                };
                this.child(turn_curl_canvas(p, dir, single, colors, fade))
            },
        );
        Some(div().absolute().inset_0().child(leaf).child(curl))
    }

    /// Corner-curl overlay while a page is being dragged (follows
    /// the pointer) or rebounding after a short drag.
    fn guide_curl_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = curl_state();
        let single = self.guide_single();
        let cover = self.guide_page == 0 && !single;
        let colors = CurlColors::from_theme(cx);
        if self.guide_drag.is_some() && self.guide_turn.is_none() && state.drag_progress > 0.003 {
            let dir = if state.drag_dir == 0 {
                1
            } else {
                state.drag_dir
            };
            return Some(
                div()
                    .absolute()
                    .inset_0()
                    .child(drag_curl_canvas(
                        state.drag_progress,
                        dir,
                        single,
                        cover,
                        colors,
                    ))
                    .into_any_element(),
            );
        }
        if let Some((seq, from, dir)) = state.rebound {
            return Some(
                div()
                    .absolute()
                    .inset_0()
                    .with_animation(
                        ("guide-rebound", seq as usize),
                        Animation::new(self.motion_duration(REBOUND_MS, cx))
                            .with_easing(|t| 1.0 - (1.0 - t) * (1.0 - t)),
                        move |this, delta| {
                            this.child(drag_curl_canvas(
                                from * (1. - delta),
                                dir,
                                single,
                                cover,
                                colors,
                            ))
                        },
                    )
                    .into_any_element(),
            );
        }
        None
    }

    pub(super) fn guide_book(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pages = eirvan_guide::book_pages();
        let total = pages.len();
        let single = self.guide_single();
        let page = self.guide_page.min(total - 1);
        let sound_on = self.shared.settings().guide_page_sound;
        let current_category = self.guide_current_category(&pages);

        let bookmarks: Vec<_> = eirvan_guide::categories()
            .into_iter()
            .enumerate()
            .map(|(index, category)| {
                let active = current_category == Some(category);
                let chapter = eirvan_guide::chapter_page(&pages, category).unwrap_or(1);
                div()
                    .id(("guide-bookmark", index))
                    .w(if active { px(104.) } else { px(88.) })
                    .px_2()
                    .py_1p5()
                    .rounded_r_xl()
                    .border_1()
                    .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                    .bg(category_color(category, cx).opacity(if active { 0.92 } else { 0.55 }))
                    .text_color(rgb(0xffffff))
                    .text_xs()
                    .font_weight(if active {
                        gpui::FontWeight::BOLD
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .shadow_sm()
                    .child(t(category))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch(Command::GuideJump(chapter), window, cx);
                    }))
            })
            .collect();

        let book_body: gpui::AnyElement = if page == 0 && !single {
            // Closed cover, centered; click to open the spread.
            h_flex()
                .size_full()
                .justify_center()
                .child(
                    div()
                        .w(relative(0.46))
                        .min_w(px(280.))
                        .h_full()
                        .child(self.guide_page_sheet(0, &pages, true, cx)),
                )
                .into_any_element()
        } else if single {
            div()
                .size_full()
                .child(self.guide_page_sheet(page, &pages, true, cx))
                .into_any_element()
        } else {
            let left = Self::guide_spread_left(page);
            let right = (left + 1).min(total - 1);
            h_flex()
                .size_full()
                .items_stretch()
                .child(self.guide_page_sheet(left, &pages, false, cx))
                // Spine shadow between the two pages.
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .bg(cx.theme().foreground.opacity(0.14))
                        .border_l_1()
                        .border_r_1()
                        .border_color(cx.theme().border.opacity(design::hairline::ROW)),
                )
                .child(self.guide_page_sheet(right, &pages, true, cx))
                .into_any_element()
        };

        v_flex()
            .id("guide-book")
            .size_full()
            .min_w_0()
            .gap_2()
            .p_3()
            .track_focus(&self.guide_focus)
            // Page-corner drag: move/release live on the root so
            // the curl follows the pointer anywhere in the book
            // area, not only over the sheet that was grabbed.
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    if this.guide_drag.is_none() {
                        return;
                    }
                    if event.pressed_button != Some(MouseButton::Left) {
                        // Released outside the window: settle the drag
                        // at the last known position.
                        this.guide_drag_release(
                            event.position.x.as_f32(),
                            event.position.y.as_f32(),
                            window,
                            cx,
                        );
                        return;
                    }
                    this.guide_drag_move(event.position.x.as_f32(), event.position.y.as_f32(), cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                    this.guide_drag_release(
                        event.position.x.as_f32(),
                        event.position.y.as_f32(),
                        window,
                        cx,
                    );
                }),
            )
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "right" | "pagedown" | "space" => this.dispatch(Command::GuideNext, window, cx),
                    "left" | "pageup" => this.dispatch(Command::GuidePrev, window, cx),
                    "escape" => this.dispatch(Command::GuideClose, window, cx),
                    "home" => this.dispatch(Command::GuideJump(0), window, cx),
                    "end" => {
                        let last = eirvan_guide::book_pages().len() - 1;
                        this.dispatch(Command::GuideJump(last), window, cx);
                    }
                    _ => {}
                }
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("guide-back")
                            .ghost()
                            .small()
                            .icon(gpui_kit_assets::IconName::ArrowLeft)
                            .label(t("返回文档"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::GuideClose, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(t("用户手册")),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("guide-floating")
                            .ghost()
                            .small()
                            .icon(gpui_kit_assets::IconName::PictureInPicture2)
                            .accessibility_label(if self.guide_floating {
                                t("悬浮窗口：开，点击切回普通")
                            } else {
                                t("悬浮窗口：关，点击悬浮")
                            })
                            .tooltip(if self.guide_floating {
                                t("悬浮窗口：开")
                            } else {
                                t("悬浮窗口")
                            })
                            .selected(self.guide_floating)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::GuideToggleFloating, window, cx);
                            })),
                    )
                    .child(
                        Button::new("guide-sound")
                            .ghost()
                            .small()
                            .icon(if sound_on {
                                gpui_kit_assets::IconName::Volume2
                            } else {
                                gpui_kit_assets::IconName::VolumeX
                            })
                            .accessibility_label(if sound_on {
                                t("翻页声：开，点击关闭")
                            } else {
                                t("翻页声：关，点击打开")
                            })
                            .tooltip(if sound_on {
                                t("翻页声：开")
                            } else {
                                t("翻页声：关")
                            })
                            .selected(sound_on)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::GuideToggleSound, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(tf(
                                "第 {} / {total} 页",
                                &[("", (page + 1).to_string()), ("total", (total).to_string())],
                            )),
                    )
                    .child(
                        Button::new("guide-close")
                            .ghost()
                            .small()
                            .icon(gpui_kit_assets::IconName::Close)
                            .accessibility_label(t("关闭手册"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::GuideClose, window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(book_body)
                            .children(self.guide_leaf(&pages, cx))
                            .children(self.guide_curl_overlay(cx)),
                    )
                    .child(
                        v_flex()
                            .flex_none()
                            .w(px(104.))
                            .gap_1()
                            .pt_10()
                            .children(bookmarks),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        Button::new("guide-prev")
                            .ghost()
                            .small()
                            .icon(gpui_kit_assets::IconName::ChevronLeft)
                            .label(t("上一页"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::GuidePrev, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(
                                "点右页/拖页角往后翻 · 点左页往前翻 · 方向键翻页 · Esc 关闭",
                            )),
                    )
                    .child(
                        Button::new("guide-next")
                            .ghost()
                            .small()
                            .icon(gpui_kit_assets::IconName::ChevronRight)
                            .label(t("下一页"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::GuideNext, window, cx);
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 0.001, "{a} != {b}");
    }

    #[test]
    fn leaf_geometry_double_page() {
        // Forward: right page flat, edge-on at the spine, landed left.
        let (left, width, spine, page) = leaf_geometry(0., 1, false);
        approx(left, 0.5);
        approx(width, 0.5);
        approx(spine, 0.5);
        approx(page, 0.5);
        let (left, width, _, _) = leaf_geometry(0.5, 1, false);
        approx(left, 0.5);
        approx(width, 0.);
        let (left, width, _, _) = leaf_geometry(1., 1, false);
        approx(left, 0.);
        approx(width, 0.5);
        // Backward mirrors it.
        let (left, width, _, _) = leaf_geometry(0., -1, false);
        approx(left, 0.);
        approx(width, 0.5);
        let (left, width, _, _) = leaf_geometry(1., -1, false);
        approx(left, 0.5);
        approx(width, 0.5);
    }

    #[test]
    fn leaf_geometry_single_page_flips_off() {
        // Forward flips around the left edge and leaves the book.
        let (left, width, _, _) = leaf_geometry(0., 1, true);
        approx(left, 0.);
        approx(width, 1.);
        let (left, width, _, _) = leaf_geometry(1., 1, true);
        approx(left, -1.);
        approx(width, 1.);
        // Backward flips around the right edge.
        let (left, width, _, _) = leaf_geometry(0., -1, true);
        approx(left, 0.);
        approx(width, 1.);
        let (left, width, _, _) = leaf_geometry(1., -1, true);
        approx(left, 1.);
        approx(width, 1.);
    }

    #[test]
    fn drag_release_decisions() {
        // Past halfway completes, short drag rebounds.
        assert_eq!(
            drag_release(0.6, 1, -200., 0., true, false),
            DragRelease::Turn(1)
        );
        assert_eq!(
            drag_release(0.5, -1, 200., 0., false, false),
            DragRelease::Turn(-1)
        );
        assert_eq!(
            drag_release(0.3, 1, -100., 0., true, false),
            DragRelease::Rebound
        );
        assert_eq!(
            drag_release(0.49, -1, 100., 0., false, false),
            DragRelease::Rebound
        );
        // Click turns by side; a flick against the curl turns by flick.
        assert_eq!(
            drag_release(0., 1, 2., 1., true, false),
            DragRelease::Turn(1)
        );
        assert_eq!(
            drag_release(0., -1, -2., 1., false, false),
            DragRelease::Turn(-1)
        );
        assert_eq!(
            drag_release(0., 1, 80., 0., true, false),
            DragRelease::Turn(-1)
        );
        // Scrolling and cancelled drags do nothing.
        assert_eq!(
            drag_release(0., 1, 2., 40., true, false),
            DragRelease::Ignore
        );
        assert_eq!(
            drag_release(0.3, 1, -100., 90., true, true),
            DragRelease::Ignore
        );
    }
}
