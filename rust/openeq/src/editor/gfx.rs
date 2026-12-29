//! Drawing helpers over the GoodLookin DRI scene, in the JUCE editor's terms (rectangles, paths,
//! justified text).

use super::theme::{self, lerp, Palette};
use goodlookindri_shell::text;
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Cmd, FontId, Image, Paint, Point, Rect, Scene, Shape};
use std::cell::RefCell;
use std::sync::Arc;

thread_local! {
    static GLYPHS: RefCell<text::GlyphCache> = RefCell::new(text::GlyphCache::default());
    static CURVE_CLIP: std::cell::Cell<Option<Clip>> = const { std::cell::Cell::new(None) };
}

struct CachedImages {
    key: (u64, u64),
    stamp: u64,
    images: Vec<(Arc<Image>, Rect)>,
}

thread_local! {
    static IMAGE_CACHE: RefCell<Vec<CachedImages>> = const { RefCell::new(Vec::new()) };
    static CACHE_CLOCK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn hash_points(seed: u64, pts: &[Point], mix_extra: impl Fn(&mut dyn FnMut(u64))) -> u64 {
    let mut h = seed;
    let mut mix = |x: u64| {
        h ^= x;
        h = h.wrapping_mul(0x100000001b3);
    };
    mix(pts.len() as u64);
    for p in pts {
        mix(p.x.to_bits() as u64);
        mix(p.y.to_bits() as u64);
    }
    mix_extra(&mut mix);
    h
}

fn curve_key(pts: &[Point], extra: impl Fn(&mut dyn FnMut(u64))) -> (u64, u64) {
    let scale = super::path_raster::current_scale().to_bits() as u64;
    let clip_sig = CURVE_CLIP.with(|c| match c.get() {
        Some(cl) => [cl.cx.to_bits(), cl.cy.to_bits(), cl.hx.to_bits(), cl.hy.to_bits(), cl.r.to_bits()].map(|v| v as u64),
        None => [0; 5],
    });
    let a = hash_points(0xcbf29ce484222325, pts, |mix| {
        mix(scale);
        for v in clip_sig { mix(v); }
        extra(mix);
    });
    let b = hash_points(0x84222325cbf29ce4, pts, |mix| {
        mix(scale ^ 0x9e3779b97f4a7c15);
        for v in clip_sig { mix(v ^ 0x12345678); }
        extra(mix);
    });
    (a, b)
}

fn cache_images(key: (u64, u64)) -> Option<Vec<(Arc<Image>, Rect)>> {
    IMAGE_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let tick = CACHE_CLOCK.with(|t| {
            let n = t.get().wrapping_add(1);
            t.set(n);
            n
        });
        if let Some(e) = cache.iter_mut().find(|e| e.key == key) {
            e.stamp = tick;
            return Some(e.images.clone());
        }
        None
    })
}

fn remember_images(key: (u64, u64), images: Vec<(Arc<Image>, Rect)>) {
    IMAGE_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let tick = CACHE_CLOCK.with(|t| {
            let n = t.get().wrapping_add(1);
            t.set(n);
            n
        });
        const MAX: usize = 64;
        if cache.len() >= MAX {
            if let Some((i, _)) = cache.iter().enumerate().min_by_key(|(_, e)| e.stamp) {
                cache.swap_remove(i);
            }
        }
        cache.push(CachedImages { key, stamp: tick, images });
    });
}

fn emit_images(s: &mut Scene, images: &[(Arc<Image>, Rect)]) {
    for (img, dest) in images {
        s.image(img, *dest, 1.0);
    }
}

pub fn zeroed_pixel_arc(n: usize) -> Arc<[u32]> {
    Arc::from(vec![0u32; n])
}

/// Solid horizontal line for the graph grid, cached as a 1:1 image across frames. Matches the
/// coverage of the centered `Line` stroke, including its round end caps.
pub fn grid_hline(s: &mut Scene, x0: f32, x1: f32, y: f32, colour: C) {
    let sc = super::path_raster::current_scale();
    let s_int = (sc - sc.round()).abs() < 1e-3 && sc >= 1.0;
    let (px0, px1, py) = ((x0 * sc).round() as i64, (x1 * sc).round() as i64, (y * sc).round() as i64);
    let whole = |v: f32| (v * sc - (v * sc).round()).abs() < 1e-3;
    if !s_int || !whole(x0) || !whole(x1) || !whole(y) || px1 <= px0 || colour.a() == 0 {
        line(s, x0, y + 0.5, x1, y + 0.5, colour, 1.0);
        return;
    }
    let hw = (sc * 0.5).max(0.5);
    let pad = hw.ceil() as i64;
    let (w, h) = ((px1 - px0 + 2 * pad) as u32, (sc.round() as u32).max(1));
    let key = (
        0x51a7u64 ^ ((w as u64) << 32) ^ (h as u64) ^ ((pad as u64) << 48),
        (colour.0 as u64) ^ (sc.to_bits() as u64),
    );
    if let Some(images) = cache_images(key) {
        emit_images(s, &images);
        return;
    }
    let mut px = zeroed_pixel_arc((w * h) as usize);
    let dst = Arc::get_mut(&mut px).expect("unique");
    let full = premul_mix(colour, colour, 0.0, 1.0);
    dst.fill(full);
    let (wu, hu) = (w as usize, h as usize);
    for row in 0..hu {
        let dy = row as f32 + 0.5 - sc * 0.5;
        for i in 0..pad {
            let dx = pad as f32 - i as f32 - 0.5;
            let cov = (hw + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            let col = if cov >= 0.999 { full } else { premul_mix(colour, colour, 0.0, cov) };
            dst[row * wu + i as usize] = col;
            dst[row * wu + (wu - 1 - i as usize)] = col;
        }
    }
    let dest = Rect::new((px0 - pad) as f32 / sc, py as f32 / sc, w as f32 / sc, h as f32 / sc);
    let images = vec![(Arc::new(Image::new(w, h, px)), dest)];
    remember_images(key, images.clone());
    emit_images(s, &images);
}

/// Solid vertical line for the graph grid, cached as a 1:1 image across frames. Matches the
/// coverage of the centered `Line` stroke, including its round end caps.
pub fn grid_vline(s: &mut Scene, x: f32, y0: f32, y1: f32, colour: C) {
    let sc = super::path_raster::current_scale();
    let s_int = (sc - sc.round()).abs() < 1e-3 && sc >= 1.0;
    let (xdev, py0, py1) = ((x * sc).round() as i64, (y0 * sc).round() as i64, (y1 * sc).round() as i64);
    let whole = |v: f32| (v * sc - (v * sc).round()).abs() < 1e-3;
    if !s_int || !whole(x) || !whole(y0) || !whole(y1) || py1 <= py0 || colour.a() == 0 {
        line(s, x + 0.5, y0, x + 0.5, y1, colour, 1.0);
        return;
    }
    let hw = (sc * 0.5).max(0.5);
    let pad = hw.ceil() as i64;
    let (w, h) = ((sc.round() as u32).max(1), (py1 - py0 + 2 * pad) as u32);
    let key = (
        0x71c3u64 ^ ((h as u64) << 32) ^ (w as u64) ^ ((pad as u64) << 48),
        (colour.0 as u64) ^ 0x55aa55aa ^ (sc.to_bits() as u64),
    );
    if let Some(images) = cache_images(key) {
        emit_images(s, &images);
        return;
    }
    let mut px = zeroed_pixel_arc((w * h) as usize);
    let dst = Arc::get_mut(&mut px).expect("unique");
    let full = premul_mix(colour, colour, 0.0, 1.0);
    dst.fill(full);
    let (wu, hu) = (w as usize, h as usize);
    for col_i in 0..wu {
        let dx = col_i as f32 + 0.5 - sc * 0.5;
        for i in 0..pad {
            let dy = pad as f32 - i as f32 - 0.5;
            let cov = (hw + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            let col = if cov >= 0.999 { full } else { premul_mix(colour, colour, 0.0, cov) };
            dst[i as usize * wu + col_i] = col;
            dst[(hu - 1 - i as usize) * wu + col_i] = col;
        }
    }
    let dest = Rect::new(xdev as f32 / sc, (py0 - pad) as f32 / sc, w as f32 / sc, h as f32 / sc);
    let images = vec![(Arc::new(Image::new(w, h, px)), dest)];
    remember_images(key, images.clone());
    emit_images(s, &images);
}

pub type R = (f32, f32, f32, f32);

pub fn rect(r: R) -> Rect {
    Rect::new(r.0, r.1, r.2, r.3)
}

pub fn inside(r: R, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

pub fn reduced(r: R, dx: f32, dy: f32) -> R {
    (r.0 + dx, r.1 + dy, (r.2 - 2.0 * dx).max(0.0), (r.3 - 2.0 * dy).max(0.0))
}

pub fn expanded(r: R, d: f32) -> R {
    reduced(r, -d, -d)
}

/// A rectangle cut from the left of `r`, which keeps the rest.
pub fn take_left(r: &mut R, w: f32) -> R {
    let w = w.min(r.2);
    let out = (r.0, r.1, w, r.3);
    r.0 += w;
    r.2 -= w;
    out
}
pub fn take_right(r: &mut R, w: f32) -> R {
    let w = w.min(r.2);
    r.2 -= w;
    (r.0 + r.2, r.1, w, r.3)
}
pub fn take_top(r: &mut R, h: f32) -> R {
    let h = h.min(r.3);
    let out = (r.0, r.1, r.2, h);
    r.1 += h;
    r.3 -= h;
    out
}
pub fn take_bottom(r: &mut R, h: f32) -> R {
    let h = h.min(r.3);
    r.3 -= h;
    (r.0, r.1 + r.3, r.2, h)
}
pub fn centred(r: R, w: f32, h: f32) -> R {
    (r.0 + (r.2 - w) * 0.5, r.1 + (r.3 - h) * 0.5, w, h)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
}

pub fn text_width(s: &str, size: f32) -> f32 {
    text::width(s, size)
}

/// Text in a box, vertically centred, cut with an ellipsis when it does not fit.
pub fn text(s: &mut Scene, r: R, label: &str, size: f32, colour: C, align: Align) {
    if label.is_empty() {
        return;
    }
    let shown = if text::width(label, size) > r.2 + 0.5 { text::ellipsize(label, size, r.2) } else { label.to_string() };
    let w = text::width(&shown, size);
    let y = r.1 + r.3 * 0.5;
    match align {
        Align::Left => s.text(Point::new(r.0, y), shown, colour, size, false),
        Align::Centre => s.text(Point::new(r.0 + r.2 * 0.5, y), shown, colour, size, true),
        Align::Right => s.text(Point::new(r.0 + r.2 - w, y), shown, colour, size, false),
    }
}

/// `text`, drawn smaller (down to `min`) when it does not fit the box at `size`, and left out
/// where not even its ellipsis fits, so it never leaves the box.
pub fn fit_text(s: &mut Scene, r: R, label: &str, size: f32, min: f32, colour: C, align: Align) {
    let w = text::width(label, size);
    if w <= r.2 + 0.5 {
        return text(s, r, label, size, colour, align);
    }
    let fit = ((size * r.2 / w * 16.0).floor() / 16.0).max(min);
    if text::width(label, fit).min(text::width("...", fit)) <= r.2 + 0.5 {
        text(s, r, label, fit, colour, align);
    }
}

pub fn fill(s: &mut Scene, r: R, colour: C) {
    s.fill_rect(rect(r), colour, colour, true);
}

pub fn fill_round(s: &mut Scene, r: R, radius: f32, colour: C) {
    s.fill_round(rect(r), radius, colour, colour, true);
}

pub fn stroke_round(s: &mut Scene, r: R, radius: f32, colour: C, width: f32) {
    s.stroke_round(rect(r), radius, colour, width);
}

/// A rounded-rect border drawn as four straight lines and four quarter arcs. The full-bbox
/// `StrokeRoundRect` SDF scans every interior pixel to ink the outline; these primitives touch only
/// the outline's own bounding boxes. The lines stop half a stroke short of each arc cap so a
/// translucent border does not double-blend at the joins.
pub fn stroke_ring(s: &mut Scene, r: R, radius: f32, colour: C, width: f32) {
    use openplugin::dri::goodlookindri::scene::Point as P;
    use std::f32::consts::{FRAC_PI_2, PI};
    let (x, y, w, h) = r;
    let rad = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    if rad <= 0.0 {
        stroke_round(s, r, radius, colour, width);
        return;
    }
    let trim = width;
    line(s, x + rad + trim, y, x + w - rad - trim, y, colour, width);
    line(s, x + w, y + rad + trim, x + w, y + h - rad - trim, colour, width);
    line(s, x + w - rad - trim, y + h, x + rad + trim, y + h, colour, width);
    line(s, x, y + h - rad - trim, x, y + rad + trim, colour, width);
    s.stroke_arc(P::new(x + rad, y + rad), rad, PI, PI + FRAC_PI_2, colour, width);
    s.stroke_arc(P::new(x + w - rad, y + rad), rad, -FRAC_PI_2, 0.0, colour, width);
    s.stroke_arc(P::new(x + w - rad, y + h - rad), rad, 0.0, FRAC_PI_2, colour, width);
    s.stroke_arc(P::new(x + rad, y + h - rad), rad, FRAC_PI_2, PI, colour, width);
}

/// A filled round rect with its edge stroked inside its bounds, on whole points so a 1px edge is crisp.
pub fn plate(s: &mut Scene, r: R, radius: f32, fill: C, edge: C, width: f32) {
    let (x, y) = (r.0.round(), r.1.round());
    let r = reduced((x, y, (r.0 + r.2).round() - x, (r.1 + r.3).round() - y), width * 0.5, width * 0.5);
    fill_round(s, r, radius, fill);
    stroke_round(s, r, radius, edge, width);
}

/// [`plate`] with an outline that only rasterises its border.
pub fn plate_ring(s: &mut Scene, r: R, radius: f32, fill: C, edge: C, width: f32) {
    let (x, y) = (r.0.round(), r.1.round());
    let r = reduced((x, y, (r.0 + r.2).round() - x, (r.1 + r.3).round() - y), width * 0.5, width * 0.5);
    fill_round(s, r, radius, fill);
    stroke_ring(s, r, radius, edge, width);
}

pub fn line(s: &mut Scene, x0: f32, y0: f32, x1: f32, y1: f32, colour: C, width: f32) {
    s.line(Point::new(x0, y0), Point::new(x1, y1), colour, width);
}

pub fn hline(s: &mut Scene, y: f32, x0: f32, x1: f32, colour: C) {
    if x1 > x0 {
        fill(s, (x0, y, x1 - x0, 1.0), colour);
    }
}

pub fn vline(s: &mut Scene, x: f32, y0: f32, y1: f32, colour: C) {
    if y1 > y0 {
        fill(s, (x, y0, 1.0, y1 - y0), colour);
    }
}

pub fn ellipse(s: &mut Scene, r: R, colour: C) {
    s.fill_ellipse_solid(rect(r), colour);
}

pub fn stroke_ellipse(s: &mut Scene, r: R, colour: C, width: f32) {
    s.stroke_ellipse(rect(r), colour, width);
}

pub fn circle_r(cx: f32, cy: f32, r: f32) -> R {
    (cx - r, cy - r, 2.0 * r, 2.0 * r)
}

pub fn set_raster_scale(scale: f32) {
    super::path_raster::set_scale(scale);
}

pub fn polyline(s: &mut Scene, pts: &[Point], colour: C, width: f32) {
    if pts.len() < 2 {
        return;
    }
    if pts.len() < 48 {
        s.stroke_poly(pts.to_vec(), colour, width, false);
        return;
    }
    if !stroke_columns(s, pts, colour, width) && !super::path_raster::stroke(s, pts, colour, width) {
        s.stroke_poly(pts.to_vec(), colour, width, false);
    }
}

/// A path closed down to `base_y` and filled with a vertical gradient from `top` (at y = `y_top`)
/// to `bottom`.
pub fn fill_under(s: &mut Scene, pts: &[Point], base_y: f32, top: C, bottom: C) {
    if pts.len() < 2 {
        return;
    }
    if fill_under_columns(s, pts, base_y, top, bottom) {
        return;
    }
    let mut poly = Vec::with_capacity(pts.len() + 2);
    poly.extend_from_slice(pts);
    poly.push(Point::new(pts[pts.len() - 1].x, base_y));
    poly.push(Point::new(pts[0].x, base_y));
    fill_polygon(s, &poly, top, bottom);
}

/// Clip for the curve images of the current analyzer pass: the plot's rounded rect in device coords.
pub fn set_curve_clip(r: R, radius: f32) {
    let scale = super::path_raster::current_scale();
    if scale > 0.0 {
        CURVE_CLIP.with(|c| c.set(Some(Clip::new(rect(r), radius, scale, 0.0, 0.0))));
    }
}

pub fn clear_curve_clip() {
    CURVE_CLIP.with(|c| c.set(None));
}

/// Applies the active curve clip to the rounded corners of an opaque device-pixel image placed at
/// `(x0, y0)` (device pixels), converting clipped corner pixels to premultiplied alpha.
pub fn clip_image_corners(px: &mut [u32], w: usize, h: usize, x0: i64, y0: i64) {
    let Some(clip) = CURVE_CLIP.with(|c| c.get()) else { return };
    let pad = (clip.r.max(0.0) + 2.0).ceil() as i64;
    let left = (clip.cx - clip.hx).round() as i64;
    let right = (clip.cx + clip.hx).round() as i64;
    let top = (clip.cy - clip.hy).round() as i64;
    let bottom = (clip.cy + clip.hy).round() as i64;
    for (cx0, cy0) in [(left, top), (right - pad, top), (left, bottom - pad), (right - pad, bottom - pad)] {
        let bx0 = cx0.max(x0).max(left);
        let by0 = cy0.max(y0).max(top);
        let bx1 = (cx0 + pad).min(x0 + w as i64).min(right);
        let by1 = (cy0 + pad).min(y0 + h as i64).min(bottom);
        if bx1 <= bx0 || by1 <= by0 {
            continue;
        }
        for y in by0..by1 {
            for x in bx0..bx1 {
                let cc = clip.coverage(x as f32 + 0.5, y as f32 + 0.5);
                if cc >= 0.999 {
                    continue;
                }
                let idx = (y - y0) as usize * w + (x - x0) as usize;
                let p = px[idx];
                if cc <= 0.001 {
                    px[idx] = 0;
                } else {
                    let ch = |c: u32| (c as f32 * cc).round().min(255.0) as u32;
                    px[idx] = (ch((p >> 24) & 255) << 24) | (ch((p >> 16) & 255) << 16) | (ch((p >> 8) & 255) << 8) | ch(p & 255);
                }
            }
        }
    }
}

fn premul_mix(top: C, bottom: C, t: f32, cov: f32) -> u32 {
    let col = top.mix(bottom, t);
    let a = col.alpha_f() * cov;
    let pa = (a * 255.0).round() as u32;
    let ch = |c: u8| (c as f32 * a).round() as u32;
    (pa << 24) | (ch(col.r()) << 16) | (ch(col.g()) << 8) | ch(col.b())
}

/// Splits columns into vertical strips by estimated blit cost: pixels plus a penalty for very
/// narrow images, whose destination rows touch one cache line per pixel.
fn pack_strips(cols: &[(f32, f32)]) -> Vec<(usize, usize, i64, i64)> {
    const MAX_W: usize = 64;
    const SPLIT_COST: f32 = 15.0;
    let n = cols.len();
    let mut out = Vec::new();
    let mut j = 0;
    while j < n {
        let mut lo = cols[j].0;
        let mut hi = cols[j].1;
        let mut i = j + 1;
        while i < n && i - j < MAX_W {
            let nlo = lo.min(cols[i].0);
            let nhi = hi.max(cols[i].1);
            let w = i + 1 - j;
            let grown = w as f32 * (nhi.ceil() - nlo.floor()).max(0.0);
            let prev = (w - 1) as f32 * (hi.ceil() - lo.floor()).max(0.0);
            let alone = (cols[i].1.ceil() - cols[i].0.floor()).max(0.0);
            if grown - prev - alone > SPLIT_COST {
                break;
            }
            lo = nlo;
            hi = nhi;
            i += 1;
        }
        out.push((j, i, lo.floor() as i64, hi.ceil() as i64));
        j = i;
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn strip_images(cols: &[(f32, f32)], x_base: i64, scale: f32, bx0: f32, bx1: f32, by0: f32, inv_d: f32, top: C, bottom: C, solid: bool, lut: &[u32; 256]) -> Vec<(Arc<Image>, Rect)> {
    let mut out = Vec::new();
    if cols.is_empty() {
        return out;
    }
    let clip = CURVE_CLIP.with(|c| c.get());
    let scale_s = inv_d * 255.0;
    let sq = (scale_s * 65536.0) as i64;
    let cq = (-(bx0 + by0) * scale_s * 65536.0 + 32768.0) as i64;
    let lut0 = lut[0];
    for (j, i, y0, y1) in pack_strips(cols) {
        let w = i - j;
        let h = (y1 - y0).max(0) as usize;
        if w == 0 || h == 0 {
            continue;
        }
        let xdev0 = (x_base + j as i64) as f32;
        let strip_clip = clip.filter(|c| !c.covers_rect(xdev0, xdev0 + w as f32, y0 as f32, y1 as f32));
        let mut arc = zeroed_pixel_arc(w * h);
        let px = Arc::get_mut(&mut arc).expect("unique");
        for (k, ci) in (j..i).enumerate() {
            let (lo, hi) = cols[ci];
            let xdev = x_base + ci as i64;
            let xc = xdev as f32 + 0.5;
            let hcov = ((xc + 0.5).min(bx1) - (xc - 0.5).max(bx0)).clamp(0.0, 1.0);
            if hcov <= 0.0 {
                continue;
            }
            let r0 = (lo.floor() as i64).max(y0);
            let r1 = (hi.ceil() as i64).min(y1);
            let full0 = (lo.ceil() as i64).max(r0).min(r1);
            let full1 = (hi.floor() as i64).min(r1).max(full0);
            let mut paint = |a: i64, b: i64, full: bool| {
                if b <= a {
                    return;
                }
                let mut q = (xdev + a + 1) * sq + cq;
                for ar in a..b {
                    let qrow = q;
                    q += sq;
                    let py = ar as f32 + 0.5;
                    let mut cov = if full { hcov } else { ((hi.min((ar + 1) as f32) - lo.max(ar as f32)).clamp(0.0, 1.0)) * hcov };
                    if cov <= 0.0 {
                        continue;
                    }
                    if let Some(c) = strip_clip {
                        cov *= c.coverage(xc, py);
                        if cov <= 0.0 {
                            continue;
                        }
                    }
                    let p = if solid {
                        if cov >= 0.999 { lut0 } else { premul_mix(top, bottom, 0.0, cov) }
                    } else if cov >= 0.999 {
                        lut[((qrow >> 16).clamp(0, 255)) as usize]
                    } else {
                        let t = ((xc - bx0 + (py - by0)) * inv_d).clamp(0.0, 1.0);
                        premul_mix(top, bottom, t, cov)
                    };
                    px[(ar - y0) as usize * w + k] = p;
                }
            };
            paint(r0, full0, false);
            paint(full0, full1, true);
            paint(full1, r1, false);
        }
        let dest = Rect::new((x_base + j as i64) as f32 / scale, y0 as f32 / scale, w as f32 / scale, h as f32 / scale);
        out.push((Arc::new(Image::new(w as u32, h as u32, arc)), dest));
    }
    out
}

/// Builds the area between an x-monotonic curve and `base_y` as compact column strips of
/// premultiplied pixels, with no polygon distance scan.
#[allow(clippy::too_many_lines)]
struct FillCols {
    cols: Vec<(f32, f32)>,
    x_base: i64,
    bx0: f32,
    bx1: f32,
    by0: f32,
    inv_d: f32,
    solid: bool,
}

fn fill_column_data(pts: &[Point], base_y: f32, sc: f32, top: C, bottom: C) -> Result<Option<FillCols>, ()> {
    if !(sc > 0.0) || !base_y.is_finite() || (top.a() == 0 && bottom.a() == 0) {
        return Err(());
    }
    let n = pts.len();
    if pts.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) || pts.windows(2).any(|w| w[1].x < w[0].x) {
        return Err(());
    }
    let mut ymin = base_y;
    let mut ymax = base_y;
    for p in pts {
        ymin = ymin.min(p.y);
        ymax = ymax.max(p.y);
    }
    let bx0 = pts[0].x * sc;
    let bx1 = pts[n - 1].x * sc;
    let by0 = ymin * sc;
    let by1 = ymax * sc;
    if !(bx1 > bx0) || !(by1 > by0) {
        return Ok(None);
    }
    let x0 = (bx0.floor() as i64).max(-1_000_000);
    let x1 = (bx1.ceil() as i64).min(1_000_000);
    let w = x1 - x0;
    if w <= 0 || w > 20_000 {
        return Err(());
    }
    let scaled: Vec<(f32, f32)> = pts.iter().map(|p| (p.x * sc, p.y * sc)).collect();
    let base_dev = base_y * sc;
    let mut cols = vec![(0.0f32, 0.0f32); w as usize];
    let mut first = usize::MAX;
    let mut last = 0usize;
    let mut seg = 0usize;
    for (ci, col) in cols.iter_mut().enumerate() {
        let xc = x0 as f32 + ci as f32 + 0.5;
        while seg + 1 < n && scaled[seg + 1].0 < xc {
            seg += 1;
        }
        let yc = if xc <= scaled[0].0 {
            scaled[0].1
        } else if xc >= scaled[n - 1].0 {
            scaled[n - 1].1
        } else {
            let (ax, ay) = scaled[seg];
            let (bx, by) = scaled[seg + 1];
            let dx = bx - ax;
            if dx > 0.0 { ay + (by - ay) * ((xc - ax) / dx) } else { by }
        };
        *col = (yc.min(base_dev), yc.max(base_dev));
        if (yc - base_dev).abs() >= 0.5 {
            if first == usize::MAX {
                first = ci;
            }
            last = ci;
        }
    }
    if first == usize::MAX {
        return Ok(None);
    }
    let x_base = x0 + first as i64;
    let inv_d = 1.0 / ((bx1 - bx0) + (by1 - by0)).max(1e-3);
    Ok(Some(FillCols { cols: cols[first..=last].to_vec(), x_base, bx0, bx1, by0, inv_d, solid: top == bottom }))
}

fn fill_lut(top: C, bottom: C, solid: bool) -> [u32; 256] {
    let mut lut = [0u32; 256];
    if solid {
        lut.fill(premul_mix(top, bottom, 0.0, 1.0));
    } else {
        for (i, e) in lut.iter_mut().enumerate() {
            *e = premul_mix(top, bottom, i as f32 / 255.0, 1.0);
        }
    }
    lut
}

fn fill_under_columns(s: &mut Scene, pts: &[Point], base_y: f32, top: C, bottom: C) -> bool {
    let sc = super::path_raster::current_scale();
    let key = curve_key(pts, |mix| {
        mix(base_y.to_bits() as u64);
        mix(top.0 as u64);
        mix(bottom.0 as u64);
    });
    if let Some(images) = cache_images(key) {
        emit_images(s, &images);
        return true;
    }
    let data = match fill_column_data(pts, base_y, sc, top, bottom) {
        Err(()) => return false,
        Ok(None) => return true,
        Ok(Some(d)) => d,
    };
    let lut = fill_lut(top, bottom, data.solid);
    let images = strip_images(&data.cols, data.x_base, sc, data.bx0, data.bx1, data.by0, data.inv_d, top, bottom, data.solid, &lut);
    remember_images(key, images.clone());
    emit_images(s, &images);
    true
}

type StrokeRegion = (Vec<(f32, f32)>, i64);

fn stroke_column_data(pts: &[Point], width: f32, sc: f32, colour: C) -> Result<Option<StrokeRegion>, ()> {
    if !(sc > 0.0) || !width.is_finite() || colour.a() == 0 {
        return Err(());
    }
    if pts.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) || pts.windows(2).any(|w| w[1].x < w[0].x) {
        return Err(());
    }
    let dev: Vec<(f32, f32)> = pts.iter().map(|p| (p.x * sc, p.y * sc)).collect();
    let hw = (width * sc).max(1.0) * 0.5;
    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    for p in &dev {
        min_x = min_x.min(p.0);
        max_x = max_x.max(p.0);
    }
    let xs = (min_x - hw).floor() as i64;
    let xe = (max_x + hw).ceil() as i64;
    let wcols = xe - xs;
    if wcols <= 0 || wcols > 30_000 {
        return Err(());
    }
    let mut lo = vec![f32::MAX; wcols as usize];
    let mut hi = vec![f32::MIN; wcols as usize];
    for i in 0..dev.len() - 1 {
        let (ax, ay) = dev[i];
        let (bx, by) = dev[i + 1];
        let (dx, dy) = (bx - ax, by - ay);
        let len = (dx * dx + dy * dy).sqrt();
        if len <= 1e-6 {
            continue;
        }
        let (nx, ny) = (-dy / len * hw, dx / len * hw);
        let corners = [
            (ax + nx, ay + ny),
            (bx + nx, by + ny),
            (bx - nx, by - ny),
            (ax - nx, ay - ny),
        ];
        let smin = ax.min(bx) - hw;
        let smax = ax.max(bx) + hw;
        let c0 = (smin.floor() as i64).max(xs);
        let c1 = (smax.ceil() as i64).min(xe);
        for xdev in c0..c1 {
            let xc = xdev as f32 + 0.5;
            if xc < smin || xc > smax {
                continue;
            }
            let mut ylo = f32::MAX;
            let mut yhi = f32::MIN;
            for e in 0..4 {
                let p = corners[e];
                let q = corners[(e + 1) % 4];
                if (p.0 - xc) * (q.0 - xc) <= 0.0 && (p.0 - q.0).abs() > 1e-6 {
                    let t = (xc - p.0) / (q.0 - p.0);
                    let y = p.1 + (q.1 - p.1) * t;
                    ylo = ylo.min(y);
                    yhi = yhi.max(y);
                }
            }
            for (ex, ey) in [(ax, ay), (bx, by)] {
                let d = xc - ex;
                if d.abs() <= hw {
                    let half = (hw * hw - d * d).max(0.0).sqrt();
                    ylo = ylo.min(ey - half);
                    yhi = yhi.max(ey + half);
                }
            }
            if yhi >= ylo {
                let k = (xdev - xs) as usize;
                lo[k] = lo[k].min(ylo);
                hi[k] = hi[k].max(yhi);
            }
        }
    }
    let mut first = usize::MAX;
    let mut last = 0usize;
    for k in 0..wcols as usize {
        if hi[k] >= lo[k] {
            if first == usize::MAX {
                first = k;
            }
            last = k;
        }
    }
    if first == usize::MAX {
        return Ok(None);
    }
    let cols: Vec<(f32, f32)> = (first..=last).map(|k| (lo[k], hi[k])).collect();
    Ok(Some((cols, xs + first as i64)))
}

fn stroke_columns(s: &mut Scene, pts: &[Point], colour: C, width: f32) -> bool {
    let sc = super::path_raster::current_scale();
    let key = curve_key(pts, |mix| {
        mix(colour.0 as u64);
        mix(width.to_bits() as u64);
    });
    if let Some(images) = cache_images(key) {
        emit_images(s, &images);
        return true;
    }
    let (cols, x_base) = match stroke_column_data(pts, width, sc, colour) {
        Err(()) => return false,
        Ok(None) => return true,
        Ok(Some(v)) => v,
    };
    let solid_lut = [premul_mix(colour, colour, 0.0, 1.0); 256];
    let images = strip_images(&cols, x_base, sc, f32::NEG_INFINITY, f32::INFINITY, 0.0, 1.0, colour, colour, true, &solid_lut);
    remember_images(key, images.clone());
    emit_images(s, &images);
    true
}

fn blend_premul_over(dst: &mut u32, src: u32) {
    let sa = src >> 24;
    if sa == 0 {
        return;
    }
    let d = *dst;
    if d == 0 {
        *dst = src;
        return;
    }
    if sa == 255 {
        *dst = src;
        return;
    }
    let inv = 255 - sa;
    let da = d >> 24;
    let oa = sa + (da * inv + 127) / 255;
    let mix = |s: u32, dv: u32| (s + (dv * inv + 127) / 255).min(255);
    *dst = (oa.min(255) << 24)
        | (mix((src >> 16) & 255, (d >> 16) & 255) << 16)
        | (mix((src >> 8) & 255, (d >> 8) & 255) << 8)
        | mix(src & 255, d & 255);
}

/// Draws one x-monotonic curve's fill and its strokes in a single set of compact column strips.
/// Returns false when the caller should fall back to `fill_under` and `polyline`.
#[allow(clippy::too_many_lines)]
pub fn curve_fill_strokes(s: &mut Scene, pts: &[Point], base_y: f32, top: C, bottom: C, strokes: &[(C, f32)]) -> bool {
    let sc = super::path_raster::current_scale();
    if !(sc > 0.0) || pts.len() < 2 {
        return false;
    }
    let key = curve_key(pts, |mix| {
        mix(base_y.to_bits() as u64);
        mix(top.0 as u64);
        mix(bottom.0 as u64);
        mix(strokes.len() as u64);
        for &(col, w) in strokes {
            mix(col.0 as u64);
            mix(w.to_bits() as u64);
        }
    });
    if let Some(images) = cache_images(key) {
        emit_images(s, &images);
        return true;
    }
    let fill = match fill_column_data(pts, base_y, sc, top, bottom) {
        Err(()) => return false,
        Ok(None) => None,
        Ok(Some(d)) => Some(d),
    };
    let mut stroke_data = Vec::with_capacity(strokes.len());
    for &(col, w) in strokes {
        match stroke_column_data(pts, w, sc, col) {
            Err(()) => return false,
            Ok(None) => {}
            Ok(Some((cols, x_base))) => stroke_data.push((cols, x_base, col)),
        }
    }
    if fill.is_none() && stroke_data.is_empty() {
        return true;
    }
    let mut xmin = i64::MAX;
    let mut xmax = i64::MIN;
    if let Some(f) = &fill {
        xmin = xmin.min(f.x_base);
        xmax = xmax.max(f.x_base + f.cols.len() as i64);
    }
    for (cols, x_base, _) in &stroke_data {
        xmin = xmin.min(*x_base);
        xmax = xmax.max(*x_base + cols.len() as i64);
    }
    let wcols = (xmax - xmin) as usize;
    let mut cols: Vec<(f32, f32)> = Vec::with_capacity(wcols);
    for i in 0..wcols {
        let xdev = xmin + i as i64;
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        if let Some(f) = &fill {
            let k = xdev - f.x_base;
            if k >= 0 && (k as usize) < f.cols.len() {
                let (a, b) = f.cols[k as usize];
                lo = lo.min(a);
                hi = hi.max(b);
            }
        }
        for (scols, sbase, _) in &stroke_data {
            let k = xdev - *sbase;
            if k >= 0 && (k as usize) < scols.len() {
                let (a, b) = scols[k as usize];
                lo = lo.min(a);
                hi = hi.max(b);
            }
        }
        if hi < lo {
            lo = 0.0;
            hi = 0.0;
        }
        cols.push((lo, hi));
    }
    let clip = CURVE_CLIP.with(|c| c.get());
    let lut = fill_lut(top, bottom, top == bottom);
    let scale_s = fill.as_ref().map(|f| f.inv_d * 255.0).unwrap_or(0.0);
    let sq = (scale_s * 65536.0) as i64;
    let cq = fill.as_ref().map(|f| (-(f.bx0 + f.by0) * scale_s * 65536.0 + 32768.0) as i64).unwrap_or(0);
    let solid = top == bottom;
    let mut out = Vec::new();
    for (j, i, y0, y1) in pack_strips(&cols) {
        let w = i - j;
        let h = (y1 - y0).max(0) as usize;
        if w == 0 || h == 0 {
            continue;
        }
        let xdev0 = (xmin + j as i64) as f32;
        let strip_clip = clip.filter(|c| !c.covers_rect(xdev0, xdev0 + w as f32, y0 as f32, y1 as f32));
        let mut arc = zeroed_pixel_arc(w * h);
        let px = Arc::get_mut(&mut arc).expect("unique");
        if let Some(f) = &fill {
            for k in 0..w {
                let xdev = xmin + (j + k) as i64;
                let ci = xdev - f.x_base;
                if ci < 0 || ci as usize >= f.cols.len() {
                    continue;
                }
                let (lo, hi) = f.cols[ci as usize];
                let xc = xdev as f32 + 0.5;
                let hcov = ((xc + 0.5).min(f.bx1) - (xc - 0.5).max(f.bx0)).clamp(0.0, 1.0);
                if hcov <= 0.0 {
                    continue;
                }
                let r0 = (lo.floor() as i64).max(y0);
                let r1 = (hi.ceil() as i64).min(y1);
                let full0 = (lo.ceil() as i64).max(r0).min(r1);
                let full1 = (hi.floor() as i64).min(r1).max(full0);
                let mut paint = |a: i64, b: i64, full: bool| {
                    let mut q = (xdev + a + 1) * sq + cq;
                    for ar in a..b {
                        let qrow = q;
                        q += sq;
                        let py = ar as f32 + 0.5;
                        let mut cov = if full { hcov } else { ((hi.min((ar + 1) as f32) - lo.max(ar as f32)).clamp(0.0, 1.0)) * hcov };
                        if cov <= 0.0 {
                            continue;
                        }
                        if let Some(c) = strip_clip {
                            cov *= c.coverage(xc, py);
                            if cov <= 0.0 {
                                continue;
                            }
                        }
                        let p = if solid {
                            if cov >= 0.999 { lut[0] } else { premul_mix(top, bottom, 0.0, cov) }
                        } else if cov >= 0.999 {
                            lut[((qrow >> 16).clamp(0, 255)) as usize]
                        } else {
                            let t = ((xc - f.bx0 + (py - f.by0)) * f.inv_d).clamp(0.0, 1.0);
                            premul_mix(top, bottom, t, cov)
                        };
                        px[(ar - y0) as usize * w + k] = p;
                    }
                };
                paint(r0, full0, false);
                paint(full0, full1, true);
                paint(full1, r1, false);
            }
        }
        for (scols, sbase, colour) in &stroke_data {
            let full_src = premul_mix(*colour, *colour, 0.0, 1.0);
            for k in 0..w {
                let xdev = xmin + (j + k) as i64;
                let ci = xdev - *sbase;
                if ci < 0 || ci as usize >= scols.len() {
                    continue;
                }
                let (lo, hi) = scols[ci as usize];
                if hi < lo {
                    continue;
                }
                let xc = xdev as f32 + 0.5;
                let r0 = (lo.floor() as i64).max(y0);
                let r1 = (hi.ceil() as i64).min(y1);
                let full0 = (lo.ceil() as i64).max(r0).min(r1);
                let full1 = (hi.floor() as i64).min(r1).max(full0);
                let mut paint = |a: i64, b: i64, full: bool| {
                    for ar in a..b {
                        let py = ar as f32 + 0.5;
                        let mut cov = if full { 1.0 } else { (hi.min((ar + 1) as f32) - lo.max(ar as f32)).clamp(0.0, 1.0) };
                        if cov <= 0.0 {
                            continue;
                        }
                        if let Some(c) = strip_clip {
                            cov *= c.coverage(xc, py);
                            if cov <= 0.0 {
                                continue;
                            }
                        }
                        let src = if cov >= 0.999 { full_src } else { premul_mix(*colour, *colour, 0.0, cov) };
                        let idx = (ar - y0) as usize * w + k;
                        blend_premul_over(&mut px[idx], src);
                    }
                };
                paint(r0, full0, false);
                paint(full0, full1, true);
                paint(full1, r1, false);
            }
        }
        let dest = Rect::new((xmin + j as i64) as f32 / sc, y0 as f32 / sc, w as f32 / sc, h as f32 / sc);
        out.push((Arc::new(Image::new(w as u32, h as u32, arc)), dest));
    }
    remember_images(key, out.clone());
    emit_images(s, &out);
    true
}

/// A closed polygon. Long ones are baked; short ones stay on `fill_poly`.
pub fn fill_polygon(s: &mut Scene, pts: &[Point], top: C, bottom: C) {
    if pts.len() >= 3 && !super::path_raster::fill(s, pts, top, bottom) {
        s.fill_poly(pts.to_vec(), top, bottom);
    }
}


#[derive(Clone, Copy)]
struct Clip {
    cx: f32,
    cy: f32,
    hx: f32,
    hy: f32,
    r: f32,
}

impl Clip {
    fn new(rect: Rect, radius: f32, scale: f32, ox: f32, oy: f32) -> Self {
        Self {
            cx: rect.x * scale - ox + rect.w * 0.5 * scale,
            cy: rect.y * scale - oy + rect.h * 0.5 * scale,
            hx: rect.w * 0.5 * scale,
            hy: rect.h * 0.5 * scale,
            r: radius * scale,
        }
    }
    /// True when every pixel centre inside the device rect gets full clip coverage.
    fn covers_rect(&self, x0: f32, x1: f32, y0: f32, y1: f32) -> bool {
        let (left, right) = (self.cx - self.hx, self.cx + self.hx);
        let (top, bottom) = (self.cy - self.hy, self.cy + self.hy);
        if x0 < left - 0.01 || x1 > right + 0.01 || y0 < top - 0.01 || y1 > bottom + 0.01 {
            return false;
        }
        let r = self.r.min(self.hx).min(self.hy).max(0.0);
        let near_x = x0 < left + r || x1 > right - r;
        let near_y = y0 < top + r || y1 > bottom - r;
        !(near_x && near_y)
    }
    fn coverage(&self, px: f32, py: f32) -> f32 {
        let r = self.r.min(self.hx).min(self.hy).max(0.0);
        let qx = (px - self.cx).abs() - (self.hx - r);
        let qy = (py - self.cy).abs() - (self.hy - r);
        let d = if qx > 0.0 || qy > 0.0 {
            let (ax, ay) = (qx.max(0.0), qy.max(0.0));
            (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - r
        } else {
            qx.max(qy) - r
        };
        (0.5 - d).clamp(0.0, 1.0)
    }
}

struct AlphaCanvas {
    w: usize,
    h: usize,
    ox: f32,
    oy: f32,
    scale: f32,
    px: Vec<u32>,
    clips: Vec<Clip>,
    dist: Vec<f32>,
    lift: [u8; 256],
}

fn luma(c: C) -> u32 {
    2 * c.r() as u32 + 5 * c.g() as u32 + c.b() as u32
}

impl AlphaCanvas {
    fn new(w: usize, h: usize, ox: f32, oy: f32, scale: f32) -> Self {
        let lift = std::array::from_fn(|i| {
            let v = (i as f32 / 255.0).powf(1.0 / 1.45) * 255.0;
            v.round().clamp(0.0, 255.0) as u8
        });
        Self { w, h, ox, oy, scale, px: vec![0; w * h], clips: Vec::new(), dist: Vec::new(), lift }
    }

    fn clip_cov(&self, px: f32, py: f32) -> f32 {
        let mut cov = 1.0;
        for c in &self.clips {
            cov *= c.coverage(px, py);
            if cov <= 0.0 {
                return 0.0;
            }
        }
        cov
    }

    fn blend_idx(&mut self, idx: usize, col: C, cov: f32) {
        if cov <= 0.0 {
            return;
        }
        let sa = (col.alpha_f() * cov * 255.0).round().clamp(0.0, 255.0) as u32;
        if sa == 0 {
            return;
        }
        if sa == 255 && cov >= 0.999 {
            self.px[idx] = 0xff00_0000 | (col.0 & 0x00ff_ffff);
            return;
        }
        let a = col.alpha_f() * cov;
        let ch = |v: u8| (v as f32 * a).round().clamp(0.0, 255.0) as u32;
        let (sr, sg, sb) = (ch(col.r()), ch(col.g()), ch(col.b()));
        let d = self.px[idx];
        if d == 0 {
            self.px[idx] = (sa << 24) | (sr << 16) | (sg << 8) | sb;
            return;
        }
        let inv = 255 - sa;
        let da = d >> 24;
        let oa = sa + (da * inv + 127) / 255;
        let mix = |s: u32, dv: u32| s + (dv * inv + 127) / 255;
        let dr = (d >> 16) & 255;
        let dg = (d >> 8) & 255;
        let db = d & 255;
        self.px[idx] = (oa.min(255) << 24) | (mix(sr, dr).min(255) << 16) | (mix(sg, dg).min(255) << 8) | mix(sb, db).min(255);
    }

    fn fill_solid_span(&mut self, y: usize, xa: usize, xb: usize, col: C) {
        if xb <= xa || col.a() == 0 {
            return;
        }
        let row = y * self.w;
        if col.a() == 255 {
            let v = 0xff00_0000 | (col.0 & 0x00ff_ffff);
            self.px[row + xa..row + xb].fill(v);
            return;
        }
        let a = col.alpha_f();
        let sa = (a * 255.0).round().clamp(0.0, 255.0) as u32;
        let inv = 255 - sa;
        let ch = |v: u8| (v as f32 * a).round().clamp(0.0, 255.0) as u32;
        let (sr, sg, sb) = (ch(col.r()), ch(col.g()), ch(col.b()));
        let src = (sa << 24) | (sr << 16) | (sg << 8) | sb;
        for idx in row + xa..row + xb {
            let d = self.px[idx];
            if d == 0 {
                self.px[idx] = src;
                continue;
            }
            let oa = sa + ((d >> 24) * inv + 127) / 255;
            let mix = |s: u32, dv: u32| (s + (dv * inv + 127) / 255).min(255);
            self.px[idx] = (oa.min(255) << 24) | (mix(sr, (d >> 16) & 255) << 16) | (mix(sg, (d >> 8) & 255) << 8) | mix(sb, d & 255);
        }
    }

    fn lx(&self, x: f32) -> f32 {
        x * self.scale - self.ox
    }
    fn ly(&self, y: f32) -> f32 {
        y * self.scale - self.oy
    }

    fn fill_grad(top: C, bottom: C, vertical: bool, rx: f32, ry: f32, rw: f32, rh: f32, px: f32, py: f32) -> C {
        if top == bottom {
            return top;
        }
        let t = if vertical {
            (py - ry) / rh.max(1e-3)
        } else {
            ((px - rx) + (py - ry)) / (rw + rh).max(1e-3)
        };
        top.mix(bottom, t)
    }

    fn fill_rect_cmd(&mut self, rect: Rect, top: C, bottom: C, vertical: bool) {
        let (rx, ry, rw, rh) = (self.lx(rect.x), self.ly(rect.y), rect.w * self.scale, rect.h * self.scale);
        if rw <= 0.0 || rh <= 0.0 || (top.a() == 0 && bottom.a() == 0) {
            return;
        }
        let x0 = (rx.floor() as i64).clamp(0, self.w as i64);
        let y0 = (ry.floor() as i64).clamp(0, self.h as i64);
        let x1 = ((rx + rw).ceil() as i64).clamp(0, self.w as i64);
        let y1 = ((ry + rh).ceil() as i64).clamp(0, self.h as i64);
        let solid = top == bottom;
        let fast = solid && self.clips.is_empty();
        let xs_full = (rx.ceil() as i64).clamp(x0, x1);
        let xe_full = (((rx + rw - 1.0).floor() as i64) + 1).clamp(x0, x1);
        for y in y0..y1 {
            let py = y as f32 + 0.5 + self.oy;
            let cy = ((y as f32 + 1.0).min(ry + rh) - (y as f32).max(ry)).clamp(0.0, 1.0);
            if cy <= 0.0 {
                continue;
            }
            if fast && cy >= 0.999 && xe_full > xs_full {
                self.fill_solid_span(y as usize, xs_full as usize, xe_full as usize, top);
                for x in (x0..xs_full).chain(xe_full..x1) {
                    let cx = ((x as f32 + 1.0).min(rx + rw) - (x as f32).max(rx)).clamp(0.0, 1.0);
                    let cov = cx * cy;
                    if cov <= 0.0 {
                        continue;
                    }
                    self.blend_idx(y as usize * self.w + x as usize, top, cov);
                }
                continue;
            }
            for x in x0..x1 {
                let px = x as f32 + 0.5 + self.ox;
                let cx = ((x as f32 + 1.0).min(rx + rw) - (x as f32).max(rx)).clamp(0.0, 1.0);
                let cov = cx * cy;
                if cov <= 0.0 {
                    continue;
                }
                let cov = cov * self.clip_cov(px, py);
                if cov <= 0.0 {
                    continue;
                }
                let col = if solid { top } else { Self::fill_grad(top, bottom, vertical, rx + self.ox, ry + self.oy, rw, rh, px, py) };
                let idx = y as usize * self.w + x as usize;
                self.blend_idx(idx, col, cov);
            }
        }
    }

    fn fill_round_rect(&mut self, rect: Rect, radius: f32, top: C, bottom: C, vertical: bool) {
        let (rx, ry, rw, rh) = (self.lx(rect.x), self.ly(rect.y), rect.w * self.scale, rect.h * self.scale);
        if rw <= 0.0 || rh <= 0.0 || (top.a() == 0 && bottom.a() == 0) {
            return;
        }
        let (cx, cy, hx, hy, r) = (rx + rw * 0.5, ry + rh * 0.5, rw * 0.5, rh * 0.5, radius * self.scale);
        let r = r.min(hx).min(hy).max(0.0);
        let x0 = (rx.floor() as i64).clamp(0, self.w as i64);
        let y0 = (ry.floor() as i64).clamp(0, self.h as i64);
        let x1 = ((rx + rw).ceil() as i64).clamp(0, self.w as i64);
        let y1 = ((ry + rh).ceil() as i64).clamp(0, self.h as i64);
        let solid = top == bottom;
        let fast = solid && self.clips.is_empty();
        let ya_full = ((ry + r - 0.5).ceil() as i64).max(y0);
        let yb_full = (((ry + rh - r - 0.5).floor() as i64) + 1).min(y1);
        let xs_full = (rx.ceil() as i64).clamp(x0, x1);
        let xe_full = (((rx + rw - 1.0).floor() as i64) + 1).clamp(x0, x1);
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            if fast && y >= ya_full && y < yb_full && xe_full > xs_full {
                self.fill_solid_span(y as usize, xs_full as usize, xe_full as usize, top);
                for x in (x0..xs_full).chain(xe_full..x1) {
                    let px = x as f32 + 0.5;
                    let cov = (0.5 - ((px - cx).abs() - hx)).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        self.blend_idx(y as usize * self.w + x as usize, top, cov);
                    }
                }
                continue;
            }
            let qy = (py - cy).abs() - (hy - r);
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let qx = (px - cx).abs() - (hx - r);
                let cov = if qx <= 0.0 && qy <= 0.0 {
                    1.0
                } else {
                    let d = if qx > 0.0 || qy > 0.0 {
                        let (ax, ay) = (qx.max(0.0), qy.max(0.0));
                        (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - r
                    } else {
                        qx.max(qy) - r
                    };
                    (0.5 - d).clamp(0.0, 1.0)
                };
                if cov <= 0.0 {
                    continue;
                }
                let gx = px + self.ox;
                let gy = py + self.oy;
                let cc = self.clip_cov(gx, gy);
                if cc <= 0.0 {
                    continue;
                }
                let col = if solid { top } else { Self::fill_grad(top, bottom, vertical, rx + self.ox, ry + self.oy, rw, rh, gx, gy) };
                self.blend_idx(y as usize * self.w + x as usize, col, cov * cc);
            }
        }
    }

    fn stroke_round_rect(&mut self, rect: Rect, radius: f32, colour: C, width: f32) {
        if colour.a() == 0 {
            return;
        }
        let (rx, ry, rw, rh) = (self.lx(rect.x), self.ly(rect.y), rect.w * self.scale, rect.h * self.scale);
        if rw <= 0.0 || rh <= 0.0 {
            return;
        }
        let hw = (width * self.scale).max(1.0) * 0.5;
        let (cx, cy, hx, hy, r) = (rx + rw * 0.5, ry + rh * 0.5, rw * 0.5, rh * 0.5, radius * self.scale);
        let r = r.min(hx).min(hy).max(0.0);
        let pad = hw + 0.5;
        let bx0 = ((cx - hx - pad).floor() as i64).clamp(0, self.w as i64);
        let by0 = ((cy - hy - pad).floor() as i64).clamp(0, self.h as i64);
        let bx1 = ((cx + hx + pad).ceil() as i64).clamp(0, self.w as i64);
        let by1 = ((cy + hy + pad).ceil() as i64).clamp(0, self.h as i64);
        let band = (r + pad).ceil() as i64;
        let row = |c: &mut Self, y: i64, xa: i64, xb: i64| {
            let py = y as f32 + 0.5;
            let qy = (py - cy).abs() - (hy - r);
            for x in xa..xb {
                let px = x as f32 + 0.5;
                let qx = (px - cx).abs() - (hx - r);
                let d = if qx > 0.0 || qy > 0.0 {
                    let (ax, ay) = (qx.max(0.0), qy.max(0.0));
                    (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - r
                } else {
                    qx.max(qy) - r
                };
                let cov = (0.5 - (d.abs() - hw)).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let gx = px + c.ox;
                let gy = py + c.oy;
                let cc = c.clip_cov(gx, gy);
                if cc <= 0.0 {
                    continue;
                }
                c.blend_idx(y as usize * c.w + x as usize, colour, cov * cc);
            }
        };
        let top_end = (by0 + band).min(by1);
        let bot_start = (by1 - band).max(by0);
        for y in by0..top_end {
            row(self, y, bx0, bx1);
        }
        for y in top_end..bot_start {
            let left_end = (bx0 + band).min(bx1);
            row(self, y, bx0, left_end);
            let right_start = (bx1 - band).max(bx0);
            if right_start > left_end {
                row(self, y, right_start, bx1);
            }
        }
        for y in bot_start.max(top_end)..by1 {
            row(self, y, bx0, bx1);
        }
    }

    fn fill_ellipse(&mut self, rect: Rect, top: C, bottom: C, vertical: bool) {
        let (rx, ry, rw, rh) = (self.lx(rect.x), self.ly(rect.y), rect.w * self.scale, rect.h * self.scale);
        if rw <= 0.0 || rh <= 0.0 || (top.a() == 0 && bottom.a() == 0) {
            return;
        }
        let (cx, cy, a, b) = (rx + rw * 0.5, ry + rh * 0.5, rw * 0.5, rh * 0.5);
        let x0 = (rx.floor() as i64).clamp(0, self.w as i64);
        let y0 = (ry.floor() as i64).clamp(0, self.h as i64);
        let x1 = ((rx + rw).ceil() as i64).clamp(0, self.w as i64);
        let y1 = ((ry + rh).ceil() as i64).clamp(0, self.h as i64);
        let solid = top == bottom;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let dy = (py - cy) / b;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let dx = (px - cx) / a;
                let d = ((dx * dx + dy * dy).sqrt() - 1.0) * a.min(b);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let gx = px + self.ox;
                let gy = py + self.oy;
                let cc = self.clip_cov(gx, gy);
                if cc <= 0.0 {
                    continue;
                }
                let col = if solid { top } else { Self::fill_grad(top, bottom, vertical, rx + self.ox, ry + self.oy, rw, rh, gx, gy) };
                self.blend_idx(y as usize * self.w + x as usize, col, cov * cc);
            }
        }
    }

    fn stroke_ellipse(&mut self, rect: Rect, colour: C, width: f32) {
        if colour.a() == 0 {
            return;
        }
        let (rx, ry, rw, rh) = (self.lx(rect.x), self.ly(rect.y), rect.w * self.scale, rect.h * self.scale);
        if rw <= 0.0 || rh <= 0.0 {
            return;
        }
        let hw = (width * self.scale).max(1.0) * 0.5;
        let (cx, cy, a, b) = (rx + rw * 0.5, ry + rh * 0.5, rw * 0.5, rh * 0.5);
        let x0 = ((rx - hw).floor() as i64).clamp(0, self.w as i64);
        let y0 = ((ry - hw).floor() as i64).clamp(0, self.h as i64);
        let x1 = ((rx + rw + hw).ceil() as i64).clamp(0, self.w as i64);
        let y1 = ((ry + rh + hw).ceil() as i64).clamp(0, self.h as i64);
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let dy = (py - cy) / b;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let dx = (px - cx) / a;
                let d = ((dx * dx + dy * dy).sqrt() - 1.0) * a.min(b);
                let cov = (0.5 - (d.abs() - hw)).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let gx = px + self.ox;
                let gy = py + self.oy;
                let cc = self.clip_cov(gx, gy);
                if cc <= 0.0 {
                    continue;
                }
                self.blend_idx(y as usize * self.w + x as usize, colour, cov * cc);
            }
        }
    }

    fn line(&mut self, a: Point, b: Point, colour: C, width: f32) {
        if colour.a() == 0 {
            return;
        }
        let (ax, ay, bx, by) = (self.lx(a.x), self.ly(a.y), self.lx(b.x), self.ly(b.y));
        let hw = (width * self.scale).max(1.0) * 0.5;
        let x0 = ((ax.min(bx) - hw - 0.5).floor() as i64).clamp(0, self.w as i64);
        let y0 = ((ay.min(by) - hw - 0.5).floor() as i64).clamp(0, self.h as i64);
        let x1 = ((ax.max(bx) + hw + 0.5).ceil() as i64).clamp(0, self.w as i64);
        let y1 = ((ay.max(by) + hw + 0.5).ceil() as i64).clamp(0, self.h as i64);
        let (vx, vy) = (bx - ax, by - ay);
        let l2 = vx * vx + vy * vy;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let t = if l2 > 0.0 { (((px - ax) * vx + (py - ay) * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                let (dx, dy) = (px - ax - vx * t, py - ay - vy * t);
                let cov = (hw + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let gx = px + self.ox;
                let gy = py + self.oy;
                let cc = self.clip_cov(gx, gy);
                if cc <= 0.0 {
                    continue;
                }
                self.blend_idx(y as usize * self.w + x as usize, colour, cov * cc);
            }
        }
    }

    fn stroke_poly(&mut self, pts: &[Point], colour: C, width: f32, closed: bool) {
        if pts.len() < 2 || colour.a() == 0 {
            return;
        }
        let hw = (width * self.scale).max(1.0) * 0.5;
        let local: Vec<Point> = pts.iter().map(|p| Point::new(self.lx(p.x), self.ly(p.y))).collect();
        let mut bb = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in &local {
            bb = [bb[0].min(p.x), bb[1].min(p.y), bb[2].max(p.x), bb[3].max(p.y)];
        }
        let x0 = ((bb[0] - hw - 0.5).floor() as i64).clamp(0, self.w as i64);
        let y0 = ((bb[1] - hw - 0.5).floor() as i64).clamp(0, self.h as i64);
        let x1 = ((bb[2] + hw + 0.5).ceil() as i64).clamp(0, self.w as i64);
        let y1 = ((bb[3] + hw + 0.5).ceil() as i64).clamp(0, self.h as i64);
        let (bw, bh) = ((x1 - x0).max(0) as usize, (y1 - y0).max(0) as usize);
        if bw == 0 || bh == 0 {
            return;
        }
        let n = bw * bh;
        self.dist.clear();
        self.dist.resize(n, f32::MAX);
        let count = if closed { local.len() } else { local.len() - 1 };
        for i in 0..count {
            let a = local[i];
            let b = local[(i + 1) % local.len()];
            let (vx, vy) = (b.x - a.x, b.y - a.y);
            let l2 = vx * vx + vy * vy;
            let sx0 = ((a.x.min(b.x) - hw - 0.5).floor() as i64).clamp(x0, x1) as usize;
            let sy0 = ((a.y.min(b.y) - hw - 0.5).floor() as i64).clamp(y0, y1) as usize;
            let sx1 = ((a.x.max(b.x) + hw + 0.5).ceil() as i64).clamp(x0, x1) as usize;
            let sy1 = ((a.y.max(b.y) + hw + 0.5).ceil() as i64).clamp(y0, y1) as usize;
            for y in sy0..sy1 {
                let py = y as f32 + 0.5;
                let row = (y - y0 as usize) * bw;
                for x in sx0..sx1 {
                    let px = x as f32 + 0.5;
                    let t = if l2 > 0.0 { (((px - a.x) * vx + (py - a.y) * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                    let (dx, dy) = (px - a.x - vx * t, py - a.y - vy * t);
                    let d2 = dx * dx + dy * dy;
                    let idx = row + (x - x0 as usize);
                    if d2 < self.dist[idx] {
                        self.dist[idx] = d2;
                    }
                }
            }
        }
        let reach = (hw + 0.5) * (hw + 0.5);
        for y in 0..bh {
            for x in 0..bw {
                let d2 = self.dist[y * bw + x];
                if d2 >= reach {
                    continue;
                }
                let cov = (hw + 0.5 - d2.sqrt()).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let gx = x0 as f32 + x as f32 + 0.5 + self.ox;
                let gy = y0 as f32 + y as f32 + 0.5 + self.oy;
                let cc = self.clip_cov(gx, gy);
                if cc <= 0.0 {
                    continue;
                }
                self.blend_idx((y0 as usize + y) * self.w + (x0 as usize + x), colour, cov * cc);
            }
        }
    }

    fn stroke_arc(&mut self, center: Point, radius: f32, from: f32, to: f32, colour: C, width: f32) {
        let steps = (((to - from).abs() * radius * self.scale / 2.0).ceil() as usize).clamp(4, 512);
        let pts: Vec<Point> = (0..=steps)
            .map(|i| {
                let a = from + (to - from) * i as f32 / steps as f32;
                Point::new(center.x + radius * a.cos(), center.y + radius * a.sin())
            })
            .collect();
        self.stroke_poly(&pts, colour, width, false);
    }

    fn poly_signed(pts: &[Point], closed: bool, px: f32, py: f32) -> f32 {
        let n = pts.len();
        let mut inside = false;
        let mut d = f32::MAX;
        let mut j = n - 1;
        for i in 0..n {
            let a = pts[i];
            let b = pts[j];
            if (a.y > py) != (b.y > py) && px < (b.x - a.x) * (py - a.y) / (b.y - a.y) + a.x {
                inside = !inside;
            }
            let (vx, vy) = (b.x - a.x, b.y - a.y);
            let (wx, wy) = (px - a.x, py - a.y);
            let l2 = vx * vx + vy * vy;
            let t = if l2 > 0.0 { ((wx * vx + wy * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let (dx, dy) = (wx - vx * t, wy - vy * t);
            d = d.min((dx * dx + dy * dy).sqrt());
            j = i;
        }
        let _ = closed;
        if inside { -d } else { d }
    }

    fn fill_poly(&mut self, pts: &[Point], top: C, bottom: C, diagonal: bool) {
        if pts.len() < 3 || (top.a() == 0 && bottom.a() == 0) {
            return;
        }
        let local: Vec<Point> = pts.iter().map(|p| Point::new(self.lx(p.x), self.ly(p.y))).collect();
        let mut bb = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in &local {
            bb = [bb[0].min(p.x), bb[1].min(p.y), bb[2].max(p.x), bb[3].max(p.y)];
        }
        let x0 = (bb[0].floor() as i64).clamp(0, self.w as i64);
        let y0 = (bb[1].floor() as i64).clamp(0, self.h as i64);
        let x1 = (bb[2].ceil() as i64).clamp(0, self.w as i64);
        let y1 = (bb[3].ceil() as i64).clamp(0, self.h as i64);
        let solid = top == bottom;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let d = Self::poly_signed(&local, true, px, py);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let gx = px + self.ox;
                let gy = py + self.oy;
                let cc = self.clip_cov(gx, gy);
                if cc <= 0.0 {
                    continue;
                }
                let (rx, ry, rw, rh) = (bb[0] + self.ox, bb[1] + self.oy, bb[2] - bb[0], bb[3] - bb[1]);
                let col = if solid { top } else { Self::fill_grad(top, bottom, !diagonal, rx, ry, rw, rh, gx, gy) };
                self.blend_idx(y as usize * self.w + x as usize, col, cov * cc);
            }
        }
    }

    fn shadow(&mut self, shape: Shape, sigma: f32, color: C) {
        let (rect, radius, ellipse) = match shape {
            Shape::Round(r, rad) => (r, rad, false),
            Shape::Ellipse(r) => (r, 0.0, true),
        };
        let (rx, ry, rw, rh) = (self.lx(rect.x), self.ly(rect.y), rect.w * self.scale, rect.h * self.scale);
        let sg = (sigma * self.scale).max(0.3);
        let pad = sg * 3.5;
        let x0 = ((rx - pad).floor() as i64).clamp(0, self.w as i64);
        let y0 = ((ry - pad).floor() as i64).clamp(0, self.h as i64);
        let x1 = ((rx + rw + pad).ceil() as i64).clamp(0, self.w as i64);
        let y1 = ((ry + rh + pad).ceil() as i64).clamp(0, self.h as i64);
        let (cx, cy, hx, hy, r) = (rx + rw * 0.5, ry + rh * 0.5, rw * 0.5, rh * 0.5, radius * self.scale);
        let k = std::f32::consts::FRAC_1_SQRT_2 / sg;
        let af = color.alpha_f();
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let d = if ellipse {
                    let a = hx.max(1e-3);
                    let b = hy.max(1e-3);
                    let dx = (px - cx) / a;
                    let dy = (py - cy) / b;
                    ((dx * dx + dy * dy).sqrt() - 1.0) * a.min(b)
                } else {
                    let qx = (px - cx).abs() - (hx - r);
                    let qy = (py - cy).abs() - (hy - r);
                    if qx > 0.0 || qy > 0.0 {
                        let (ax, ay) = (qx.max(0.0), qy.max(0.0));
                        (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - r
                    } else {
                        qx.max(qy) - r
                    }
                };
                let cov = 0.5 * erfc(d * k) * af;
                if cov <= 1.0 / 512.0 {
                    continue;
                }
                let gx = px + self.ox;
                let gy = py + self.oy;
                let cc = self.clip_cov(gx, gy);
                if cc <= 0.0 {
                    continue;
                }
                let idx = y as usize * self.w + x as usize;
                let alpha = cov * cc;
                // It darkens the panel here, and covers the graph where the panel lets it through.
                let a = alpha.clamp(0.0, 1.0);
                let dv = self.px[idx];
                let da = dv >> 24;
                let through = a * (255 - da) as f32;
                let ch = |s: u8, dv: u32| {
                    let s = s as f32 / 255.0;
                    (dv as f32 * (1.0 - a * (1.0 - s)) + through * s).round() as u32
                };
                let (dr, dg, db) = ((dv >> 16) & 255, (dv >> 8) & 255, dv & 255);
                self.px[idx] = ((da + through.round() as u32) << 24) | (ch(color.r(), dr) << 16) | (ch(color.g(), dg) << 8) | ch(color.b(), db);
            }
        }
    }

    fn text(&mut self, at: Point, label: &str, colour: C, size: f32, center: bool, font: FontId) {
        if label.is_empty() || colour.a() == 0 {
            return;
        }
        let px = text::quantise(size * self.scale);
        let total = text::width_in(font, label, px);
        let x0 = at.x * self.scale - if center { total * 0.5 } else { 0.0 } - self.ox;
        let baseline = at.y * self.scale + px * text::MIDDLE - self.oy;
        let lift = self.lift;
        GLYPHS.with(|g| {
            let mut glyphs = g.borrow_mut();
            let mut prefix = String::new();
            for c in label.chars() {
                let pen = text::width_in(font, &prefix, px);
                prefix.push(c);
                let glyph = glyphs.get_in(font, c, px);
                let ox = (x0 + pen).round() as i64 + glyph.left as i64;
                let oy = (baseline - glyph.top as f32).round() as i64;
                for row in 0..glyph.height {
                    let py = oy + row as i64;
                    if py < 0 || py >= self.h as i64 {
                        continue;
                    }
                    for col in 0..glyph.width {
                        let bx = ox + col as i64;
                        if bx < 0 || bx >= self.w as i64 {
                            continue;
                        }
                        let cov = glyph.coverage[row * glyph.width + col];
                        if cov == 0 {
                            continue;
                        }
                        let gx = bx as f32 + 0.5 + self.ox;
                        let gy = py as f32 + 0.5 + self.oy;
                        let cc = self.clip_cov(gx, gy);
                        if cc <= 0.0 {
                            continue;
                        }
                        let idx = py as usize * self.w + bx as usize;
                        let d = self.px[idx];
                        let dl = luma(C(0xff00_0000 | ((d >> 16) & 255) << 16 | ((d >> 8) & 255) << 8 | (d & 255)));
                        let c = if luma(colour) > dl {
                            lift[cov as usize] as f32 / 255.0
                        } else {
                            cov as f32 / 255.0
                        };
                        self.blend_idx(idx, colour, c * cc);
                    }
                }
            }
        });
    }

    fn draw(&mut self, cmd: &Cmd) {
        match cmd {
            Cmd::FillRect { rect, top, bottom, vertical } => self.fill_rect_cmd(*rect, *top, *bottom, *vertical),
            Cmd::FillRoundRect { rect, radius, top, bottom, vertical } => self.fill_round_rect(*rect, *radius, *top, *bottom, *vertical),
            Cmd::StrokeRoundRect { rect, radius, color, width } => self.stroke_round_rect(*rect, *radius, *color, *width),
            Cmd::FillEllipse { rect, top, bottom, diagonal } => self.fill_ellipse(*rect, *top, *bottom, !*diagonal),
            Cmd::StrokeEllipse { rect, color, width } => self.stroke_ellipse(*rect, *color, *width),
            Cmd::Line { a, b, color, width } => self.line(*a, *b, *color, *width),
            Cmd::FillPoly { pts, top, bottom, diagonal } => self.fill_poly(pts, *top, *bottom, *diagonal),
            Cmd::StrokePoly { pts, color, width, closed } => self.stroke_poly(pts, *color, *width, *closed),
            Cmd::StrokeArc { center, radius, from, to, color, width } => self.stroke_arc(*center, *radius, *from, *to, *color, *width),
            Cmd::Text { at, text, color, size, center } => self.text(*at, text, *color, *size, *center, FontId::DEFAULT),
            Cmd::ClipRound { rect, radius } => self.clips.push(Clip::new(*rect, *radius, self.scale, 0.0, 0.0)),
            Cmd::PopClip => { self.clips.pop(); }
            Cmd::Shadow { shape, sigma, color } => self.shadow(*shape, *sigma, *color),
            Cmd::Fill { shape, paint, feather, .. } => {
                let rect = match shape { Shape::Round(r, _) | Shape::Ellipse(r) => *r };
                let col = match paint { Paint::Solid(c) => *c, Paint::Linear { stops, .. } => stops.first(), Paint::Radial { stops, .. } | Paint::Conic { stops, .. } => stops.first() };
                let r = if *feather > 0.0 { expanded((rect.x, rect.y, rect.w, rect.h), -*feather) } else { (rect.x, rect.y, rect.w, rect.h) };
                let rad = match shape { Shape::Round(_, radius) => *radius, Shape::Ellipse(_) => r.3.min(r.2) * 0.5 };
                self.fill_round_rect(Rect::new(r.0, r.1, r.2, r.3), rad, col, col, true);
            }
            Cmd::Image { .. } | Cmd::Font(_) | Cmd::InnerShadow { .. } | _ => {}
        }
    }
}

fn erfc(x: f32) -> f32 {
    let z = x.abs();
    let p = 1.0 + z * (0.278393 + z * (0.230389 + z * (0.000972 + z * 0.078108)));
    let p2 = p * p;
    let r = 1.0 / (p2 * p2);
    if x >= 0.0 { r } else { 2.0 - r }
}

/// Emits the non-empty tiles of a premultiplied device-pixel image as tightly placed 1:1 images.
pub fn emit_image_tiles(s: &mut Scene, buf: &[u32], w: usize, h: usize, x0: i64, y0: i64, scale: f32) {
    let mut ty = 0;
    while ty < h {
        let bh = (h - ty).min(CHROME_TILE_H);
        let mut tx = 0;
        while tx < w {
            let tw = (w - tx).min(CHROME_TILE_W);
            let mut any = false;
            for row in ty..ty + bh {
                if buf[row * w + tx..row * w + tx + tw].iter().any(|&p| p != 0) {
                    any = true;
                    break;
                }
            }
            if any {
                let mut px = Vec::with_capacity(tw * bh);
                for row in ty..ty + bh {
                    px.extend_from_slice(&buf[row * w + tx..row * w + tx + tw]);
                }
                let img = Arc::new(Image::new(tw as u32, bh as u32, px));
                let dest = Rect::new((x0 + tx as i64) as f32 / scale, (y0 + ty as i64) as f32 / scale, tw as f32 / scale, bh as f32 / scale);
                s.image(&img, dest, 1.0);
            }
            tx += tw;
        }
        ty += bh;
    }
}

fn grow(b: &mut [f32; 4], x0: f32, y0: f32, x1: f32, y1: f32) {
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return;
    }
    b[0] = b[0].min(x0);
    b[1] = b[1].min(y0);
    b[2] = b[2].max(x1);
    b[3] = b[3].max(y1);
}

fn shape_rect(shape: Shape) -> (Rect, f32) {
    match shape {
        Shape::Round(r, rad) => (r, rad),
        Shape::Ellipse(r) => (r, 0.0),
    }
}

fn stroke_poly_bounds(pts: &[Point], pad: f32, b: &mut [f32; 4]) {
    for p in pts {
        grow(b, p.x - pad, p.y - pad, p.x + pad, p.y + pad);
    }
}

fn cmd_bounds(cmd: &Cmd, b: &mut [f32; 4]) {
    match cmd {
        Cmd::FillRect { rect, .. }
        | Cmd::FillRoundRect { rect, .. }
        | Cmd::FillEllipse { rect, .. } => grow(b, rect.x, rect.y, rect.x + rect.w, rect.y + rect.h),
        Cmd::StrokeRoundRect { rect, width, .. } | Cmd::StrokeEllipse { rect, width, .. } => grow(b, rect.x - width, rect.y - width, rect.x + rect.w + width, rect.y + rect.h + width),
        Cmd::Line { a, b: c, width, .. } => grow(b, a.x.min(c.x) - width, a.y.min(c.y) - width, a.x.max(c.x) + width, a.y.max(c.y) + width),
        Cmd::FillPoly { pts, .. } | Cmd::StrokePoly { pts, .. } => stroke_poly_bounds(pts, 1.5, b),
        Cmd::StrokeArc { center, radius, color: _, width, .. } => {
            let r = radius + width + 1.0;
            grow(b, center.x - r, center.y - r, center.x + r, center.y + r);
        }
        Cmd::Text { at, text: label, size, center, .. } => {
            if !label.is_empty() {
                let w = text::width(label, *size) + 2.0;
                let x0 = if *center { at.x - w * 0.5 } else { at.x };
                let h = size * 1.2 + 2.0;
                grow(b, x0, at.y - h, x0 + w, at.y + h);
            }
        }
        Cmd::Shadow { shape, sigma, .. } => {
            let (r, _) = shape_rect(*shape);
            let pad = sigma * 3.5 + 3.0;
            grow(b, r.x - pad, r.y - pad, r.x + r.w + pad, r.y + r.h + pad);
        }
        Cmd::Fill { shape, feather, .. } => {
            let (r, _) = shape_rect(*shape);
            let pad = feather + 2.0;
            grow(b, r.x - pad, r.y - pad, r.x + r.w + pad, r.y + r.h + pad);
        }
        Cmd::Image { dest, .. } => grow(b, dest.x, dest.y, dest.x + dest.w, dest.y + dest.h),
        Cmd::InnerShadow { shape, sigma, .. } => {
            let (r, _) = shape_rect(*shape);
            let pad = sigma * 2.0 + 2.0;
            grow(b, r.x - pad, r.y - pad, r.x + r.w + pad, r.y + r.h + pad);
        }
        _ => {}
    }
}

/// A baked chrome scene kept as a premultiplied alpha buffer plus a grid of tight non-empty tiles.
pub struct BakedChrome {
    buf: Vec<u32>,
    w: usize,
    h: usize,
    x0: i64,
    y0: i64,
    scale: f32,
    cols: usize,
    rows: usize,
    grid: Vec<Option<Arc<Image>>>,
    dests: Vec<Rect>,
}

const CHROME_TILE_W: usize = 128;
const CHROME_TILE_H: usize = 64;

impl BakedChrome {
    pub fn bake(scene: &Scene, scale: f32, window: R) -> Option<Self> {
        if scene.cmds.is_empty() || !(scale > 0.0) {
            return None;
        }
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for c in &scene.cmds {
            cmd_bounds(c, &mut b);
        }
        if b[0] > b[2] || b[1] > b[3] {
            return None;
        }
        let x0 = ((b[0].max(window.0) * scale).floor() as i64 - 1).max(0);
        let y0 = ((b[1].max(window.1) * scale).floor() as i64 - 1).max(0);
        let x1 = ((b[2].min(window.0 + window.2) * scale).ceil() as i64 + 1).min((window.2 * scale).round() as i64);
        let y1 = ((b[3].min(window.1 + window.3) * scale).ceil() as i64 + 1).min((window.3 * scale).round() as i64);
        let w = (x1 - x0).max(0) as usize;
        let h = (y1 - y0).max(0) as usize;
        if w == 0 || h == 0 || w * h > 16_000_000 {
            return None;
        }
        let mut canvas = AlphaCanvas::new(w, h, x0 as f32, y0 as f32, scale);
        for c in &scene.cmds {
            canvas.draw(c);
        }
        let cols = w.div_ceil(CHROME_TILE_W);
        let rows = h.div_ceil(CHROME_TILE_H);
        let grid = vec![None; cols * rows];
        let mut dests = Vec::with_capacity(cols * rows);
        for ty in 0..rows {
            for tx in 0..cols {
                let (px0, py0) = (tx * CHROME_TILE_W, ty * CHROME_TILE_H);
                let tw = (w - px0).min(CHROME_TILE_W);
                let th = (h - py0).min(CHROME_TILE_H);
                dests.push(Rect::new((x0 + px0 as i64) as f32 / scale, (y0 + py0 as i64) as f32 / scale, tw as f32 / scale, th as f32 / scale));
            }
        }
        let mut baked = Self { buf: canvas.px, w, h, x0, y0, scale, cols, rows, grid, dests };
        let all: Vec<(usize, usize)> = (0..rows).flat_map(|ty| (0..cols).map(move |tx| (tx, ty))).collect();
        baked.refresh_tiles(&all);
        Some(baked)
    }

    pub fn matches(&self, scale: f32) -> bool {
        self.scale.to_bits() == scale.to_bits()
    }

    pub fn bounds(&self) -> R {
        (self.x0 as f32 / self.scale, self.y0 as f32 / self.scale, self.w as f32 / self.scale, self.h as f32 / self.scale)
    }

    pub fn images(&self) -> Vec<(Arc<Image>, Rect)> {
        let mut out = Vec::new();
        for (i, tile) in self.grid.iter().enumerate() {
            if let Some(img) = tile {
                out.push((img.clone(), self.dests[i]));
            }
        }
        out
    }

    fn refresh_tiles(&mut self, cells: &[(usize, usize)]) {
        for &(tx, ty) in cells {
            if tx >= self.cols || ty >= self.rows {
                continue;
            }
            let idx = ty * self.cols + tx;
            let px0 = tx * CHROME_TILE_W;
            let py0 = ty * CHROME_TILE_H;
            let tw = (self.w - px0).min(CHROME_TILE_W);
            let th = (self.h - py0).min(CHROME_TILE_H);
            let mut any = false;
            for row in py0..py0 + th {
                if self.buf[row * self.w + px0..row * self.w + px0 + tw].iter().any(|&p| p != 0) {
                    any = true;
                    break;
                }
            }
            if !any {
                self.grid[idx] = None;
                continue;
            }
            let mut px = Vec::with_capacity(tw * th);
            for row in py0..py0 + th {
                px.extend_from_slice(&self.buf[row * self.w + px0..row * self.w + px0 + tw]);
            }
            self.grid[idx] = Some(Arc::new(Image::new(tw as u32, th as u32, px)));
        }
    }

    /// Redraws only the logical `rects` of `scene` into the cached buffer and refreshes the tiles
    /// that they touch.
    pub fn update(&mut self, scene: &Scene, scale: f32, rects: &[R]) -> Vec<(Arc<Image>, Rect)> {
        if !self.matches(scale) {
            return self.images();
        }
        let mut cells: Vec<(usize, usize)> = Vec::new();
        for r in rects {
            let dx0 = ((r.0 * scale).floor() as i64 - self.x0 - 1).clamp(0, self.w as i64) as usize;
            let dy0 = ((r.1 * scale).floor() as i64 - self.y0 - 1).clamp(0, self.h as i64) as usize;
            let dx1 = (((r.0 + r.2) * scale).ceil() as i64 - self.x0 + 1).clamp(0, self.w as i64) as usize;
            let dy1 = (((r.1 + r.3) * scale).ceil() as i64 - self.y0 + 1).clamp(0, self.h as i64) as usize;
            if dx1 <= dx0 || dy1 <= dy0 {
                continue;
            }
            let ww = dx1 - dx0;
            let hh = dy1 - dy0;
            let mut canvas = AlphaCanvas::new(ww, hh, (self.x0 + dx0 as i64) as f32, (self.y0 + dy0 as i64) as f32, scale);
            for c in &scene.cmds {
                canvas.draw(c);
            }
            for row in 0..hh {
                let dst = (dy0 + row) * self.w + dx0;
                self.buf[dst..dst + ww].copy_from_slice(&canvas.px[row * ww..(row + 1) * ww]);
            }
            let tx0 = dx0 / CHROME_TILE_W;
            let tx1 = (dx1 - 1) / CHROME_TILE_W;
            let ty0 = dy0 / CHROME_TILE_H;
            let ty1 = (dy1 - 1) / CHROME_TILE_H;
            for ty in ty0..=ty1 {
                for tx in tx0..=tx1 {
                    if !cells.contains(&(tx, ty)) {
                        cells.push((tx, ty));
                    }
                }
            }
        }
        self.refresh_tiles(&cells);
        self.images()
    }
}

/// A key on the top bar or the graph: a flat plate, edged in the theme's border colour.
pub fn key(s: &mut Scene, r: R, label: &str, on: bool, back: C, back_on: C, ink: C, ink_on: C) {
    let edge = if on { lerp(back_on, ink_on, 0.4) } else { theme::get().border_subtle };
    plate(s, r, 4.0, if on { back_on } else { back }, edge, 1.0);
    fit_text(s, reduced(r, 3.0, 0.0), label, 12.0, 9.0, if on { ink_on } else { ink }, Align::Centre);
}

/// A card (SectionPanel style): a flat plate in the theme's card colour.
pub fn panel(s: &mut Scene, p: &Palette, r: R) {
    plate_ring(s, r, 6.0, p.surface_alt, p.border_subtle, 1.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use openplugin::dri::goodlookindri::scene::Cmd;

    fn paint_line_test(scale: f32, draw: impl Fn(&mut Scene)) -> Vec<u32> {
        let mut scene = Scene::new();
        scene.fill_rect(Rect::new(0.0, 0.0, 180.0, 110.0), C(0xff204060), C(0xff204060), true);
        draw(&mut scene);
        let (w, h) = ((180.0 * scale).round() as usize, (110.0 * scale).round() as usize);
        let mut fb = goodlookindri_shell::Framebuffer::new(w, h);
        fb.clear(C(0xff000000));
        fb.replay(&scene, scale);
        fb.pixels
    }

    fn mean_channel_diff(a: &[u32], b: &[u32]) -> f64 {
        let sum: u64 = a
            .iter()
            .zip(b)
            .map(|(&p, &q)| {
                let ch = |sh: u32| (((p >> sh) & 255) as i32 - ((q >> sh) & 255) as i32).unsigned_abs() as u64;
                ch(16) + ch(8) + ch(0)
            })
            .sum();
        sum as f64 / (a.len().max(1) as f64 * 3.0)
    }

    #[test]
    fn column_fill_matches_polygon_fill_without_seams() {
        let pts: Vec<Point> = (0..=80)
            .map(|i| {
                let t = i as f32 / 80.0;
                Point::new(10.0 + t * 160.0, 58.0 + (t * 11.0).sin() * 14.0 + t * 8.0)
            })
            .collect();
        let base = 96.0;
        let (top, bottom) = (C(0x7035c6f0), C(0x1235c6f0));
        for scale in [1.0f32, 2.0] {
            set_raster_scale(0.0);
            clear_curve_clip();
            let slow = paint_line_test(scale, |s| {
                let mut poly = pts.clone();
                poly.push(Point::new(pts[pts.len() - 1].x, base));
                poly.push(Point::new(pts[0].x, base));
                s.fill_poly(poly, top, bottom);
            });
            set_raster_scale(scale);
            let fast = paint_line_test(scale, |s| fill_under(s, &pts, base, top, bottom));
            set_raster_scale(0.0);
            let diff = mean_channel_diff(&slow, &fast);
            assert!(diff < 0.5, "scale {scale}: mean channel difference {diff}");
            let (w, _) = ((180.0 * scale).round() as usize, (110.0 * scale).round() as usize);
            let y = ((base - 6.0) * scale).round() as usize;
            let bg = 0xff204060u32;
            let x_start = (10.0 * scale).ceil() as usize + 1;
            let x_end = (170.0 * scale).floor() as usize - 1;
            for x in x_start..x_end {
                let p = fast[y * w + x];
                let q = fast[y * w + x - 1];
                assert_ne!(p & 0x00ff_ffff, bg, "scale {scale}: hole in the fill at column {x}");
                let d = |sh: u32| (((p >> sh) & 255) as i32 - ((q >> sh) & 255) as i32).abs();
                assert!(d(16).max(d(8)).max(d(0)) <= 3, "scale {scale}: translucent seam at column {x}");
            }
        }
    }

    #[test]
    fn column_fill_matches_the_polygon() {
        let pts: Vec<Point> = (0..=80)
            .map(|i| {
                let t = i as f32 / 80.0;
                Point::new(10.0 + t * 160.0, 58.0 + (t * 9.0).sin() * 10.0)
            })
            .collect();
        let base = 96.0;
        let strokes = [(C(0x3035c6f0), 5.0), (C(0xd035c6f0), 1.5)];
        for scale in [1.0f32, 2.0] {
            set_raster_scale(0.0);
            clear_curve_clip();
            let slow = paint_line_test(scale, |s| {
                fill_under(s, &pts, base, C(0x6035c6f0), C(0x1235c6f0));
                for &(col, w) in &strokes {
                    polyline(s, &pts, col, w);
                }
            });
            set_raster_scale(scale);
            let fast = paint_line_test(scale, |s| {
                curve_fill_strokes(s, &pts, base, C(0x6035c6f0), C(0x1235c6f0), &strokes);
            });
            set_raster_scale(0.0);
            let diff = mean_channel_diff(&slow, &fast);
            assert!(diff < 0.5, "scale {scale}: combined curve mean channel difference {diff}");
        }
    }

    #[test]
    fn column_stroke_stays_close_to_the_sdf_stroke() {
        let pts: Vec<Point> = (0..=80)
            .map(|i| {
                let t = i as f32 / 80.0;
                Point::new(10.0 + t * 160.0, 54.0 + (t * 13.0).sin() * 12.0)
            })
            .collect();
        for scale in [1.0f32, 2.0] {
            set_raster_scale(0.0);
            clear_curve_clip();
            let slow = paint_line_test(scale, |s| s.stroke_poly(pts.clone(), C(0x99ff8040), 6.0, false));
            set_raster_scale(scale);
            let fast = paint_line_test(scale, |s| polyline(s, &pts, C(0x99ff8040), 6.0));
            set_raster_scale(0.0);
            let diff = mean_channel_diff(&slow, &fast);
            assert!(diff < 0.5, "scale {scale}: stroke mean channel difference {diff}");
        }
    }

    fn baked_clip_pixels(baked: &BakedChrome) -> (u32, u32, usize) {
        let mut red = 0u32;
        let mut green = 0u32;
        let mut count = 0usize;
        for (img, _) in baked.images() {
            for &p in img.px.iter() {
                if (p >> 24) != 0 {
                    count += 1;
                    red += (p >> 16) & 255;
                    green += (p >> 8) & 255;
                }
            }
        }
        (red, green, count)
    }

    #[test]
    fn grid_lines_match_the_centered_stroke() {
        let colour = C(0x42aab6bd);
        for scale in [1.0f32, 2.0] {
            set_raster_scale(0.0);
            let slow = paint_line_test(scale, |s| {
                s.line(Point::new(10.0, 50.5), Point::new(170.0, 50.5), colour, 1.0);
                s.line(Point::new(50.5, 8.0), Point::new(50.5, 102.0), colour, 1.0);
            });
            set_raster_scale(scale);
            let fast = paint_line_test(scale, |s| {
                grid_hline(s, 10.0, 170.0, 50.0, colour);
                grid_vline(s, 50.0, 8.0, 102.0, colour);
            });
            set_raster_scale(0.0);
            let diff = mean_channel_diff(&slow, &fast);
            assert!(diff < 0.5, "scale {scale}: grid line mean channel difference {diff}");
            let (w, _) = ((180.0 * scale).round() as usize, 0);
            let mut max = 0;
            let mut at = (0usize, 0usize, 0u32, 0u32);
            for (i, (&a, &b)) in slow.iter().zip(&fast).enumerate() {
                let c = |sh: u32| (((a >> sh) & 255) as i32 - ((b >> sh) & 255) as i32).abs();
                let d = c(16).max(c(8)).max(c(0));
                if d > max { max = d; at = (i % w, i / w, a, b); }
            }
            assert!(max <= 1, "scale {scale}: grid line max channel difference {max} at {at:?}");
        }
    }

    #[test]
    fn baked_chrome_renders_clipped_contents_on_bake_and_update() {
        let mut scene = Scene::new();
        scene.clip_round(Rect::new(400.0, 400.0, 100.0, 50.0), 0.0);
        scene.fill_rect(Rect::new(360.0, 360.0, 180.0, 130.0), C(0xffff0000), C(0xffff0000), true);
        scene.pop_clip();
        let mut baked = BakedChrome::bake(&scene, 1.0, (0.0, 0.0, 1000.0, 600.0)).expect("baked chrome");
        let (red, green, count) = baked_clip_pixels(&baked);
        assert_eq!(count, 5000, "clipped red fill keeps only the clip rect");
        assert!(red > 0 && green == 0, "clipped fill rendered red");
        let mut next = Scene::new();
        next.clip_round(Rect::new(400.0, 400.0, 100.0, 50.0), 0.0);
        next.fill_rect(Rect::new(360.0, 360.0, 180.0, 130.0), C(0xff00ff00), C(0xff00ff00), true);
        next.pop_clip();
        baked.update(&next, 1.0, &[(390.0, 390.0, 120.0, 70.0)]);
        let (red, green, count) = baked_clip_pixels(&baked);
        assert_eq!(count, 5000, "updated clipped fill keeps only the clip rect");
        assert!(green > 0 && red == 0, "updated clipped fill rendered green");
    }

    #[test]
    fn a_shadow_on_baked_chrome_darkens_a_panel_and_keeps_it_opaque() {
        let panel = |shadow: bool| {
            let mut scene = Scene::new();
            scene.fill_rect(Rect::new(0.0, 0.0, 200.0, 100.0), C(0xff808080), C(0xff808080), true);
            if shadow {
                scene.shadow_round(Rect::new(80.0, 30.0, 40.0, 40.0), 8.0, 12.0, C(0x80000000));
            }
            let baked = BakedChrome::bake(&scene, 1.0, (0.0, 0.0, 200.0, 100.0)).expect("baked chrome");
            baked.images().iter().flat_map(|(i, _)| i.px.iter().copied()).collect::<Vec<u32>>()
        };
        let (plain, shaded) = (panel(false), panel(true));
        assert!(plain.iter().zip(&shaded).all(|(a, b)| a >> 24 == b >> 24), "the graph shows through the shadow");
        assert!(plain.iter().zip(&shaded).any(|(a, b)| (b & 255) + 32 < a & 255), "no shadow");
        let mut scene = Scene::new();
        scene.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), C(0xff808080), C(0xff808080), true);
        scene.shadow_round(Rect::new(80.0, 30.0, 40.0, 40.0), 8.0, 12.0, C(0x80000000));
        let baked = BakedChrome::bake(&scene, 1.0, (0.0, 0.0, 200.0, 100.0)).expect("baked chrome");
        assert!(baked.images().iter().any(|(i, _)| i.px.iter().any(|p| p >> 24 > 32 && p & 0xffffff == 0)), "no shadow over the graph");
    }

    #[test]
    fn stroke_ring_keeps_to_the_outline_and_plate_ring_fills_inside() {
        let r: R = (10.0, 20.0, 120.0, 80.0);
        let mut s = Scene::new();
        stroke_ring(&mut s, r, 6.0, C(0x80ffffff), 1.2);
        assert_eq!(s.cmds.iter().filter(|c| matches!(c, Cmd::Line { .. })).count(), 4);
        assert_eq!(s.cmds.iter().filter(|c| matches!(c, Cmd::StrokeArc { .. })).count(), 4);
        assert!(!s.cmds.iter().any(|c| matches!(c, Cmd::StrokeRoundRect { .. })));
        for c in &s.cmds {
            match c {
                Cmd::Line { a, b, .. } => {
                    for p in [a, b] {
                        assert!(p.x >= r.0 - 1e-4 && p.x <= r.0 + r.2 + 1e-4, "{p:?}");
                        assert!(p.y >= r.1 - 1e-4 && p.y <= r.1 + r.3 + 1e-4, "{p:?}");
                    }
                }
                Cmd::StrokeArc { center, radius, .. } => {
                    assert!((*radius - 6.0).abs() < 1e-4);
                    assert!((center.x - (r.0 + 6.0)).abs() < 1e-3 || (center.x - (r.0 + r.2 - 6.0)).abs() < 1e-3);
                    assert!((center.y - (r.1 + 6.0)).abs() < 1e-3 || (center.y - (r.1 + r.3 - 6.0)).abs() < 1e-3);
                }
                other => panic!("unexpected command {other:?}"),
            }
        }
        let mut p = Scene::new();
        plate_ring(&mut p, (0.0, 0.0, 40.0, 20.0), 4.0, C(0xff112233), C(0xff445566), 1.0);
        assert!(matches!(p.cmds.first(), Some(Cmd::FillRoundRect { .. })));
        assert!(!p.cmds.iter().any(|c| matches!(c, Cmd::StrokeRoundRect { .. })));
    }

}
