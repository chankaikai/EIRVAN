//! Frosted-glass fan folder painting, closer to the user's web Demo
//! (`docs/reference/folder-fan-demo.html`) within GPUI's limits.
//!
//! GPUI has no `backdrop-filter` and no element rotation, but its
//! low-level paint API does: `canvas` + `PathBuilder` can fill and
//! stroke truly rotated shapes. So the fan cards are self-drawn
//! rotated rounded rectangles (shadow layers, body, thumbnail band,
//! border) whose angle follows the same spring that spreads/lifts
//! them, matching the Demo's geometry: closed cards sit at
//! `k * 2deg`, open at `k * 13deg`, spread `k * 52px` and lift
//! `-158px + |k| * 12px` (scaled to our 264px folder box), with
//! per-card spring stiffness decreasing for the stagger delay.
//!
//! The pocket front cannot blur what is behind it in real time.
//! Instead it wears a pre-blurred texture: a synthetic scene
//! (tint gradient + soft colour blobs standing in for the cards
//! behind the glass) box-blurred on the CPU once and cached by
//! tint/theme colours, then composited under the translucent
//! gradient, highlight band and bright hairline. The texture is
//! regenerated only when its cache key (colours) changes, never
//! per frame; the cache is capped and shared by every folder with
//! the same colours, so many folders cost one texture. List rows
//! skip the texture (gradient only) as the degradation tier.
//!
//! Still not the web effect: no live backdrop blur (moving cards
//! behind the pocket do not smear through it). Captions and
//! document snippets are painted glyph by glyph along the card's
//! tilted baseline (`paint_rotated_text`), so the text line
//! tilts with the card; individual glyphs stay upright because
//! GPUI's glyph paint has no rotation transform.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{
    Bounds, Hsla, PathBuilder, Pixels, Point, RenderImage, Rgba, Styled as _, StyledImage as _,
    canvas, img, point, px,
};

/// Demo fan geometry for one card, scaled from the Demo's 300px
/// folder to our 264px box (factor 0.88).
pub struct FanPose {
    /// Horizontal offset from the closed centre position.
    pub dx: f32,
    /// Vertical lift from the closed position (positive = up).
    pub lift: f32,
    /// Card rotation in degrees (clockwise positive, like CSS).
    pub angle_deg: f32,
    /// Caption opacity: Demo captions fade in after the fan opens.
    pub caption_opacity: f32,
}

/// Pose at spring progress `delta` (0 closed, 1 open; springs may
/// overshoot past 1, which is the Demo's elastic feel). `k` is the
/// card's signed slot (-2..=2 for five cards).
pub fn fan_pose(k: f32, delta: f32) -> FanPose {
    // Demo: --spread 52px, --lift -158px, arc drop |k| * 12px,
    // closed rotate k*2deg (the --r0 values), open k*13deg.
    const SCALE: f32 = 264. / 300.;
    FanPose {
        dx: k * 52. * SCALE * delta,
        lift: (158. - k.abs() * 12.) * SCALE * delta,
        angle_deg: k * (2. + 11. * delta),
        caption_opacity: ((delta - 0.35) / 0.65).clamp(0., 1.),
    }
}

/// Fan layout inside the 264-wide zone for `count` shown cards:
/// (card width, closed left offset, spread compression). More
/// cards -> narrower cards and a compressed spread, so the outer
/// card's edge (before hover growth, which grows inward) never
/// crosses the zone at any icon scale.
pub fn fan_layout(count: usize) -> (f32, f32, f32) {
    let card_w: f32 = match count {
        5 => 124.,
        4 => 136.,
        _ => 148.,
    };
    let left = (264. - card_w) / 2.;
    let max_k = ((count as f32 - 1.) / 2.).max(0.5);
    let max_dx = ((264. - card_w) / 2. - 10.).max(0.);
    let spread_fit = (max_dx / (max_k * 52. * (264. / 300.))).min(1.);
    (card_w, left, spread_fit)
}

/// Per-card spring stiffness: Demo staggers with
/// `transition-delay: i * 48ms`; softer springs for later cards
/// lag the same way and keep velocity when retargeted mid-flight.
/// Damping is under-critical so cards overshoot like the Demo's
/// `cubic-bezier(0.34, 1.56, 0.64, 1)`.
pub fn fan_spring(index: usize) -> gpui::SpringConfig {
    gpui::SpringConfig::new(190. - index as f32 * 22., 13.5, 1.)
}

/// Rounded-rectangle perimeter points centred on `centre`, rotated
/// by `angle_deg` around `pivot` (Demo transform-origin 50% 92%).
fn rounded_rect_points(
    centre: Point<Pixels>,
    w: f32,
    h: f32,
    radius: f32,
    pivot: Point<Pixels>,
    angle_deg: f32,
) -> Vec<Point<Pixels>> {
    let r = radius.min(w / 2.).min(h / 2.);
    let (cx, cy) = (centre.x.as_f32(), centre.y.as_f32());
    let corners = [
        (cx + w / 2. - r, cy - h / 2. + r, -90.),
        (cx + w / 2. - r, cy + h / 2. - r, 0.),
        (cx - w / 2. + r, cy + h / 2. - r, 90.),
        (cx - w / 2. + r, cy - h / 2. + r, 180.),
    ];
    let (sin, cos) = angle_deg.to_radians().sin_cos();
    let (px0, py0) = (pivot.x.as_f32(), pivot.y.as_f32());
    let mut points = Vec::with_capacity(36);
    for (ccx, ccy, start) in corners {
        for step in 0..=8 {
            let a = (start + step as f32 * 11.25).to_radians();
            let x = ccx + r * a.cos();
            let y = ccy + r * a.sin();
            let (dx, dy) = (x - px0, y - py0);
            points.push(point(
                px(px0 + dx * cos - dy * sin),
                px(py0 + dx * sin + dy * cos),
            ));
        }
    }
    points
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

fn stroke_polygon(window: &mut gpui::Window, points: &[Point<Pixels>], width: f32, color: Hsla) {
    let mut builder = PathBuilder::stroke(px(width));
    builder.add_polygon(points, true);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Colours for one self-drawn fan card.
#[derive(Clone, Copy)]
pub struct FanCardPaint {
    pub body_top: Hsla,
    pub body_bottom: Hsla,
    pub thumb_top: Hsla,
    pub thumb_bottom: Hsla,
    pub border: Hsla,
    pub shadow: Hsla,
    pub accent: Hsla,
    /// Fan-open progress 0..1 driving the cast shadow
    /// （扇形影子）: closed cards sit in the pocket with a tight,
    /// faint shadow; open cards lift and their shadow drops,
    /// spreads and deepens.
    pub lift: f32,
}

/// Shadow layers for a fan card at `lift`: (vertical offset px,
/// silhouette spread px, alpha) per stacked layer, innermost
/// last. Pure so the lift curve is unit-tested.
pub fn fan_shadow_layers(lift: f32) -> [(f32, f32, f32); 4] {
    let lift = lift.clamp(0., 1.);
    let drop = 4. + 15. * lift;
    let spread = 1. + 7. * lift;
    let depth = 0.35 + 0.65 * lift;
    [
        (drop, spread, 0.07 * depth),
        (drop * 0.72, spread * 0.7, 0.10 * depth),
        (drop * 0.45, spread * 0.45, 0.13 * depth),
        (drop * 0.22, spread * 0.2, 0.16 * depth),
    ]
}

/// Text painted onto a fan card, tilting with it: name + size
/// caption under the thumbnail, and for documents the text
/// snippet inside the thumbnail with a corner badge (MD/VAN).
#[derive(Clone)]
pub struct FanCardText {
    pub name: String,
    pub size: String,
    pub snippet: Option<String>,
    pub badge: Option<&'static str>,
    pub caption_color: Hsla,
    pub caption_sub_color: Hsla,
    pub snippet_color: Hsla,
    /// Caption fade from the fan spring (0 closed, 1 open).
    pub caption_opacity: f32,
    pub scale: f32,
}

/// Paint one line of text centred on `centre` (unrotated card
/// coordinates), with every glyph placed along a baseline
/// tilted toward the card angle around `pivot`. Glyphs stay
/// upright (GPUI glyph paint has no rotation), so at the full
/// fan angle (26deg) each letter steps down a staircase and
/// the line reads as distorted — the user could not read it.
/// The text tilt is therefore capped at 9 degrees: the line
/// clearly leans with the card, the letters stay readable.
/// Overlong lines are ellipsised by width.
#[allow(clippy::too_many_arguments)]
pub fn paint_rotated_text(
    window: &mut gpui::Window,
    text: &str,
    centre: Point<Pixels>,
    pivot: Point<Pixels>,
    angle_deg: f32,
    font_size: f32,
    max_width: f32,
    color: Hsla,
    bold: bool,
) {
    if text.is_empty() || color.a <= 0.01 {
        return;
    }
    let style = window.text_style();
    let mut label: String = text.chars().take(80).collect();
    let shape = |window: &gpui::Window, label: &str| {
        let run = gpui::TextRun {
            len: label.len(),
            font: gpui::Font {
                family: style.font_family.clone(),
                features: style.font_features.clone(),
                fallbacks: style.font_fallbacks.clone(),
                weight: if bold {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::NORMAL
                },
                style: style.font_style,
            },
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(label.to_owned().into(), px(font_size), &[run], None)
    };
    let mut shaped = shape(window, &label);
    while shaped.width.as_f32() > max_width && label.chars().count() > 2 {
        label = label.chars().take(label.chars().count() - 2).collect();
        label.push('…');
        shaped = shape(window, &label);
    }
    let text_angle = angle_deg.clamp(-9., 9.);
    let (sin, cos) = text_angle.to_radians().sin_cos();
    let origin_x = centre.x.as_f32() - shaped.width.as_f32() / 2.;
    let origin_y = centre.y.as_f32() + shaped.ascent.as_f32() * 0.36;
    for run in &shaped.runs {
        for glyph in run.glyphs.iter() {
            let x = origin_x + glyph.position.x.as_f32();
            let y = origin_y + glyph.position.y.as_f32();
            let (dx, dy) = (x - pivot.x.as_f32(), y - pivot.y.as_f32());
            let at = point(
                px(pivot.x.as_f32() + dx * cos - dy * sin),
                px(pivot.y.as_f32() + dx * sin + dy * cos),
            );
            let _ = window.paint_glyph(at, run.font_id, glyph.id, px(font_size), color);
        }
    }
}

/// Canvas element painting one rotated fan card inside `bounds`:
/// soft shadow (stacked offset silhouettes), white body, thumbnail
/// band with a simple sun/mountain motif in the folder tint, and
/// the hairline border. The caption is a normal element overlaid
/// by the caller (text cannot rotate in GPUI).
pub fn fan_card_canvas(
    angle_deg: f32,
    paint: FanCardPaint,
    text: FanCardText,
) -> impl gpui::IntoElement + gpui::Styled {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            // Leave room inside the canvas for rotation + shadow.
            let card_w = w - 36.;
            let card_h = h - 30.;
            let centre = point(
                bounds.origin.x + px(w / 2.),
                bounds.origin.y + px(h / 2. - 6.),
            );
            let pivot = point(
                centre.x,
                centre.y + px(card_h * 0.42), // Demo origin 50% 92%
            );
            let radius = 14. * (card_w / 172.).clamp(0.5, 1.);
            // Shadow: Demo 0 22px 44px rgba(40,50,80,0.24) when
            // open; layers drop/spread/deepen with lift so the
            // card visibly floats out of the pocket （扇形影子）.
            for (dy, spread, alpha) in fan_shadow_layers(paint.lift) {
                let shadow_centre = point(centre.x, centre.y + px(dy));
                let points = rounded_rect_points(
                    shadow_centre,
                    card_w + spread,
                    card_h + spread * 0.6,
                    radius + spread * 0.4,
                    pivot,
                    angle_deg,
                );
                paint_polygon(window, &points, paint.shadow.opacity(alpha));
            }
            // Body.
            let body = rounded_rect_points(centre, card_w, card_h, radius, pivot, angle_deg);
            paint_polygon(
                window,
                &body,
                gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(paint.body_top, 0.),
                    gpui::linear_color_stop(paint.body_bottom, 1.),
                ),
            );
            // Thumbnail band: top ~68% of the card (Demo .thumb),
            // inset so its corners stay inside the body silhouette.
            let thumb_h = card_h * 0.68;
            let thumb_centre = point(centre.x, centre.y - px((card_h - thumb_h) / 2. - 3.));
            let thumb = rounded_rect_points(
                thumb_centre,
                card_w - 6.,
                thumb_h,
                radius - 3.,
                pivot,
                angle_deg,
            );
            paint_polygon(
                window,
                &thumb,
                gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(paint.thumb_top, 0.),
                    gpui::linear_color_stop(paint.thumb_bottom, 1.),
                ),
            );
            // Thumbnail content. Documents show their own text
            // (paper + snippet lines tilting with the card, a
            // corner triangle badge naming the format) — no blue
            // picture. Folders keep the sun/mountain motif.
            let (sin, cos) = angle_deg.to_radians().sin_cos();
            let rot = |x: f32, y: f32| {
                let (dx, dy) = (x - pivot.x.as_f32(), y - pivot.y.as_f32());
                point(
                    px(pivot.x.as_f32() + dx * cos - dy * sin),
                    px(pivot.y.as_f32() + dx * sin + dy * cos),
                )
            };
            let (tx, ty) = (thumb_centre.x.as_f32(), thumb_centre.y.as_f32());
            if let Some(snippet) = &text.snippet {
                let line_h = 12.5 * text.scale.clamp(0.7, 1.3);
                for (index, line) in snippet.lines().take(5).enumerate() {
                    let y = ty - thumb_h / 2. + 14. * text.scale + index as f32 * line_h;
                    if y > ty + thumb_h / 2. - 8. {
                        break;
                    }
                    paint_rotated_text(
                        window,
                        line,
                        point(px(tx), px(y)),
                        pivot,
                        angle_deg,
                        (8.5 * text.scale).clamp(7., 11.),
                        card_w - 22.,
                        text.snippet_color.opacity(0.85),
                        false,
                    );
                }
                if let Some(badge) = text.badge {
                    // Folded top-right corner: the paper corner
                    // is missing, the flap folds down-left with
                    // a rounded fold edge, format name on the
                    // flap. The cut-out triangle is painted in
                    // the body colour so the corner reads as
                    // absent, not covered.
                    let leg = 30. * text.scale.clamp(0.7, 1.3);
                    let corner_x = tx + (card_w - 6.) / 2.;
                    let corner_y = ty - thumb_h / 2.;
                    let cut = vec![
                        rot(corner_x - leg, corner_y),
                        rot(corner_x, corner_y),
                        rot(corner_x, corner_y + leg),
                    ];
                    paint_polygon(window, &cut, paint.body_bottom);
                    // Flap: triangle below-left of the diagonal,
                    // its fold edge bowed (rounded) via sampled
                    // quadratic points.
                    let mut flap = vec![rot(corner_x - leg, corner_y)];
                    for step in 1..6 {
                        let f = step as f32 / 6.;
                        let bow = (f * (1. - f) * 4.) * leg * 0.10;
                        flap.push(rot(
                            corner_x - leg + leg * f - bow * 0.7,
                            corner_y + leg * f - bow * 0.7,
                        ));
                    }
                    flap.push(rot(corner_x, corner_y + leg));
                    flap.push(rot(corner_x - leg * 0.72, corner_y + leg * 0.72));
                    paint_polygon(window, &flap, paint.accent.opacity(0.92));
                    paint_rotated_text(
                        window,
                        badge,
                        point(px(corner_x - leg * 0.52), px(corner_y + leg * 0.52)),
                        pivot,
                        angle_deg,
                        (7.5 * text.scale).clamp(6.5, 9.5),
                        leg,
                        Hsla::from(gpui::rgb(0xffffff)),
                        true,
                    );
                }
            } else {
                let sun_c = (tx + card_w * 0.24, ty - thumb_h * 0.24);
                let sun_r = card_w * 0.10;
                let sun: Vec<Point<Pixels>> = (0..20)
                    .map(|i| {
                        let a = i as f32 / 20. * std::f32::consts::TAU;
                        rot(sun_c.0 + sun_r * a.cos(), sun_c.1 + sun_r * a.sin())
                    })
                    .collect();
                paint_polygon(window, &sun, paint.accent.opacity(0.55));
                let base = ty + thumb_h / 2. - 4.;
                let mountains = vec![
                    rot(tx - card_w * 0.40, base),
                    rot(tx - card_w * 0.14, ty - thumb_h * 0.05),
                    rot(tx + card_w * 0.02, base),
                    rot(tx + card_w * 0.20, ty + thumb_h * 0.10),
                    rot(tx + card_w * 0.40, base),
                ];
                paint_polygon(window, &mountains, paint.accent.opacity(0.38));
            }
            // Caption under the thumbnail, tilting with the card.
            if text.caption_opacity > 0.01 {
                let caption_y = centre.y.as_f32() + card_h * 0.30;
                paint_rotated_text(
                    window,
                    &text.name,
                    point(centre.x, px(caption_y)),
                    pivot,
                    angle_deg,
                    (11.5 * text.scale).clamp(12., 15.),
                    card_w - 16.,
                    text.caption_color.opacity(text.caption_opacity),
                    true,
                );
                paint_rotated_text(
                    window,
                    &text.size,
                    point(centre.x, px(caption_y + 15. * text.scale.clamp(0.8, 1.3))),
                    pivot,
                    angle_deg,
                    (10. * text.scale).clamp(12., 13.),
                    card_w - 16.,
                    text.caption_sub_color.opacity(text.caption_opacity),
                    false,
                );
            }
            // Hairline border last, over body and thumbnail edges.
            stroke_polygon(window, &body, 1., paint.border);
        },
    )
}

/// The app's own blur channel for interior glass (GPUI 0.3
/// exposes no in-scene backdrop-blur primitive, and forking
/// the renderer for one is not worth the maintenance): three
/// separable box passes approximate a Gaussian closely enough
/// that no box edges show, each pass sliding-window O(w*h)
/// regardless of radius, run once over a downscaled cached
/// texture — never per frame. Radius is in texture pixels;
/// the texture is half resolution, so radius 6 reads as
/// roughly the Demo's 14px backdrop blur once stretched.
pub fn box_blur(pixels: &mut [u8], width: usize, height: usize, radius: usize) {
    if radius == 0 || width == 0 || height == 0 || pixels.len() < width * height * 4 {
        return;
    }
    let radius = radius.min(width.max(height));
    let mut tmp = vec![0u8; width * height * 4];
    for _ in 0..3 {
        blur_axis(pixels, &mut tmp, width, height, radius, true);
        blur_axis(&tmp, pixels, width, height, radius, false);
    }
}

/// One separable sliding-window pass. Edge handling clamps the
/// window (shrinking count), matching the old naive version.
fn blur_axis(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    horizontal: bool,
) {
    let (lines, len, stride, line_stride) = if horizontal {
        (height, width, 4, width * 4)
    } else {
        (width, height, width * 4, 4)
    };
    for line in 0..lines {
        let base = line * line_stride;
        let mut sum = [0u32; 4];
        let mut count = 0u32;
        // Prime the window for x = 0: [0, radius].
        for i in 0..=radius.min(len - 1) {
            let o = base + i * stride;
            for c in 0..4 {
                sum[c] += src[o + c] as u32;
            }
            count += 1;
        }
        for x in 0..len {
            let o = base + x * stride;
            for c in 0..4 {
                dst[o + c] = (sum[c] / count) as u8;
            }
            // Slide: drop x-radius, take x+radius+1.
            if x >= radius {
                let drop = base + (x - radius) * stride;
                for c in 0..4 {
                    sum[c] -= src[drop + c] as u32;
                }
                count -= 1;
            }
            if x + radius + 1 < len {
                let take = base + (x + radius + 1) * stride;
                for c in 0..4 {
                    sum[c] += src[take + c] as u32;
                }
                count += 1;
            }
        }
    }
}

/// Fully opaque blend of two colours (`t` of `b` over `a`).
/// Folder pockets and fan cards must not show what is behind
/// them (the user could read neighbouring cards through the
/// glass), so their gradients are pre-blended opaque colours
/// instead of translucent tints over the page: the frosted
/// look comes from the gradient/highlight/texture, not alpha.
pub fn opaque_mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let t = t.clamp(0., 1.);
    Hsla::from(Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.,
    })
}

fn rgba8(color: Hsla) -> [u8; 4] {
    let c = Rgba::from(color);
    [
        (c.r.clamp(0., 1.) * 255.) as u8,
        (c.g.clamp(0., 1.) * 255.) as u8,
        (c.b.clamp(0., 1.) * 255.) as u8,
        (c.a.clamp(0., 1.) * 255.) as u8,
    ]
}

fn mix(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let mut out = [0u8; 4];
    for i in 0..4 {
        out[i] = (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t) as u8;
    }
    out
}

/// Synthetic "behind the glass" scene, blurred: vertical
/// popover→tint gradient with soft tint/accent blobs where fan
/// cards would peek through the pocket. Half resolution.
fn frosted_texture(tint: Hsla, popover: Hsla) -> Arc<RenderImage> {
    const W: usize = 132;
    const H: usize = 76;
    let top = rgba8(popover);
    let bottom = rgba8(tint);
    let accent = rgba8(tint.opacity(1.));
    let white = [255, 255, 255, 255];
    // Blob centres/radii echo card tops behind the pocket.
    let blobs = [
        (0.22, 0.30, 0.30, accent, 0.55),
        (0.50, 0.18, 0.34, white, 0.50),
        (0.78, 0.34, 0.28, accent, 0.45),
        (0.38, 0.72, 0.40, accent, 0.30),
        (0.68, 0.80, 0.36, white, 0.35),
    ];
    let mut pixels = vec![0u8; W * H * 4];
    for y in 0..H {
        for x in 0..W {
            let mut color = mix(top, bottom, y as f32 / H as f32);
            for (bx, by, br, blob, strength) in blobs {
                let dx = x as f32 / W as f32 - bx;
                let dy = (y as f32 / H as f32 - by) * (H as f32 / W as f32);
                let d = (dx * dx + dy * dy).sqrt() / br;
                if d < 1. {
                    color = mix(color, blob, strength * (1. - d) * (1. - d));
                }
            }
            color[3] = 255;
            pixels[(y * W + x) * 4..(y * W + x) * 4 + 4].copy_from_slice(&color);
        }
    }
    box_blur(&mut pixels, W, H, 6);
    // GPUI RenderImage frames are BGRA.
    for chunk in pixels.as_chunks_mut::<4>().0 {
        chunk.swap(0, 2);
    }
    let buffer = image::ImageBuffer::from_raw(W as u32, H as u32, pixels)
        .expect("texture buffer size matches dimensions");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

type TextureCache = HashMap<(u32, u32), Arc<RenderImage>>;

fn texture_cache() -> &'static Mutex<TextureCache> {
    static CACHE: OnceLock<Mutex<TextureCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn color_key(color: Hsla) -> u32 {
    let c = rgba8(color);
    u32::from_le_bytes([c[0] >> 3, c[1] >> 3, c[2] >> 3, c[3] >> 3])
}

/// Cached frosted texture for a tint/popover pair. Quantised keys
/// keep theme/tint variations from exploding the cache; the cap
/// bounds memory when many folder colours cycle through.
pub fn frosted_image(tint: Hsla, popover: Hsla) -> Arc<RenderImage> {
    let key = (color_key(tint), color_key(popover));
    let mut cache = texture_cache().lock().expect("texture cache lock");
    if let Some(image) = cache.get(&key) {
        return image.clone();
    }
    if cache.len() >= 24 {
        cache.clear();
    }
    let image = frosted_texture(tint, popover);
    cache.insert(key, image.clone());
    image
}

/// Pocket-front frosted layer: pre-blurred texture stretched over
/// the pocket, under the caller's gradient/highlight overlays.
pub fn frosted_layer(tint: Hsla, popover: Hsla, opacity: f32) -> impl gpui::IntoElement {
    frosted_layer_radius(tint, popover, opacity, 12.)
}

/// Same frosted texture with a caller-chosen corner radius (the
/// glass context menu uses a larger one than folder pockets).
pub fn frosted_layer_radius(
    tint: Hsla,
    popover: Hsla,
    opacity: f32,
    radius: f32,
) -> impl gpui::IntoElement {
    img(frosted_image(tint, popover))
        .absolute()
        .inset_0()
        .size_full()
        .rounded(px(radius))
        .object_fit(gpui::ObjectFit::Cover)
        .opacity(opacity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fan_pose_matches_demo_geometry() {
        // Closed: slight r0 tilt, no spread/lift.
        let closed = fan_pose(-2., 0.);
        assert_eq!(closed.dx, 0.);
        assert_eq!(closed.lift, 0.);
        assert_eq!(closed.angle_deg, -4.);
        assert_eq!(closed.caption_opacity, 0.);
        // Open edge card: 13deg * k, spread 52 * 0.88 * k,
        // lift (158 - 24) * 0.88.
        let open = fan_pose(2., 1.);
        assert!((open.angle_deg - 26.).abs() < 0.01);
        assert!((open.dx - 91.52).abs() < 0.1);
        assert!((open.lift - 117.92).abs() < 0.1);
        assert_eq!(open.caption_opacity, 1.);
        // Centre card lifts most, never rotates.
        let centre = fan_pose(0., 1.);
        assert_eq!(centre.angle_deg, 0.);
        assert!(centre.lift > open.lift);
        // Spring overshoot passes the open pose (elastic feel).
        assert!(fan_pose(1., 1.08).angle_deg > fan_pose(1., 1.).angle_deg);
    }

    #[test]
    fn fan_layout_never_crosses_zone() {
        for count in 1..=5 {
            let (card_w, left, spread_fit) = fan_layout(count);
            let max_k = (count as f32 - 1.) / 2.;
            let dx = fan_pose(max_k, 1.).dx * spread_fit;
            assert!(left + dx >= 0., "count {count} left edge");
            assert!(
                left + dx + card_w <= 264.,
                "count {count} right edge {}",
                left + dx + card_w
            );
            // Closed cards are centred.
            assert!((left + card_w / 2. - 132.).abs() < 0.01);
        }
    }

    #[test]
    fn fan_shadow_drops_spreads_and_deepens_with_lift() {
        let closed = fan_shadow_layers(0.);
        let open = fan_shadow_layers(1.);
        for index in 0..4 {
            assert!(open[index].0 > closed[index].0, "drop layer {index}");
            assert!(open[index].1 > closed[index].1, "spread layer {index}");
            assert!(open[index].2 > closed[index].2, "depth layer {index}");
            assert!(open[index].2 <= 0.2);
        }
        // Out-of-range lift clamps instead of exploding.
        assert_eq!(fan_shadow_layers(2.), open);
        assert_eq!(fan_shadow_layers(-1.), closed);
    }

    #[test]
    fn fan_spring_staggers_and_overshoots() {
        assert!(fan_spring(0).stiffness > fan_spring(4).stiffness);
        let (_, ratio) = fan_spring(0).canonical();
        assert!(ratio < 1., "underdamped for overshoot, got {ratio}");
    }

    #[test]
    fn box_blur_smooths_and_preserves_size() {
        // 5x1 black-to-white step blurs into a ramp.
        let mut pixels = vec![
            0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
        ];
        box_blur(&mut pixels, 5, 1, 1);
        assert_eq!(pixels.len(), 20);
        assert!(pixels[0] < pixels[8] && pixels[8] < pixels[16]);
        assert_eq!(pixels[3], 255);
    }

    #[test]
    fn box_blur_uniform_stays_uniform_at_any_radius() {
        // Sliding window must not drift or underflow at edges,
        // even with a radius larger than the image.
        let mut pixels = [200u8, 100, 50, 255].repeat(7 * 5);
        box_blur(&mut pixels, 7, 5, 40);
        assert!(pixels.chunks(4).all(|px| px == [200, 100, 50, 255]));
        // A single bright pixel spreads but conserves roughly:
        // centre stays brightest, corners pick up some light.
        let mut pixels = [0u8, 0, 0, 255].repeat(9 * 9);
        pixels[(4 * 9 + 4) * 4] = 255;
        box_blur(&mut pixels, 9, 9, 2);
        assert!(pixels[(4 * 9 + 4) * 4] > pixels[0]);
        assert!(pixels[0] > 0);
    }

    #[test]
    fn opaque_mix_never_translucent() {
        let glass = Hsla {
            h: 0.6,
            s: 0.5,
            l: 0.5,
            a: 0.3,
        };
        let paper = Hsla {
            h: 0.,
            s: 0.,
            l: 1.,
            a: 0.5,
        };
        for t in [0., 0.35, 0.7, 1.] {
            assert_eq!(opaque_mix(paper, glass, t).a, 1.);
        }
        // Endpoints keep the endpoint colour (alpha aside).
        let mixed = Rgba::from(opaque_mix(paper, glass, 0.));
        assert!(mixed.r > 0.99 && mixed.g > 0.99 && mixed.b > 0.99);
    }

    #[test]
    fn frosted_image_is_cached_by_colour() {
        let tint = Hsla {
            h: 0.6,
            s: 0.5,
            l: 0.5,
            a: 1.,
        };
        let popover = Hsla {
            h: 0.,
            s: 0.,
            l: 1.,
            a: 1.,
        };
        let a = frosted_image(tint, popover);
        let b = frosted_image(tint, popover);
        assert_eq!(a.id, b.id);
        assert_eq!(a.frame_count(), 1);
    }
}
