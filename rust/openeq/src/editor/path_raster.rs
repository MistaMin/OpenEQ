//! Device-pixel bake of long strokes and fills.
//!
//! `StrokePoly` / `FillPoly` measure every segment at every pixel of the path's box, and a clip
//! is applied after that, so a damage rectangle does not make them cheaper. Coverage matches the
//! rasterizer. Only non-zero premul runs are blitted: a zero source is an identity `over`, and
//! runs do not overlap. The u8 premul step can move a translucent pixel by one level at scale 1
//! and above, and by two when the stroke is about one device pixel wide. Opaque interiors match.
//!
//! A frame that repeats the same points, colours, width and scale reuses the images. The cache
//! commits only when this frame baked something, so a damage skip that sets the scale and clears
//! it does not drop them.

use openplugin::dri::goodlookindri::color::Color;
use openplugin::dri::goodlookindri::scene::{Image, Point, Rect, Scene};
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Instant;

const MIN_POINTS: usize = 48;
const MAX_PIXELS: usize = 8_000_000;

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(0.0) };
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::new());
    static CACHE: RefCell<Cache> = RefCell::new(Cache::new());
}

struct Scratch {
    dist: Vec<f32>,
    seen: Vec<u32>,
    inside: Vec<u32>,
    stamp: u32,
    touched: Vec<u32>,
    row: Vec<u32>,
    /// Crossings for one scanline, indexed by device row minus `y0`.
    buckets: Vec<Vec<f32>>,
}

impl Scratch {
    fn new() -> Self {
        Self {
            dist: Vec::new(),
            seen: Vec::new(),
            inside: Vec::new(),
            stamp: 0,
            touched: Vec::new(),
            row: Vec::new(),
            buckets: Vec::new(),
        }
    }
}

struct Part {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
    px: Vec<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    a: u64,
    b: u64,
}

struct Baked {
    key: Key,
    parts: Vec<(Arc<Image>, Rect)>,
    pixels: u64,
    bbox: u64,
}

struct Cache {
    prev: Vec<Baked>,
    cur: Vec<Baked>,
    started: bool,
    hits: u64,
    misses: u64,
    images: u64,
    pixels: u64,
    bbox: u64,
    stroke_ns: u128,
    fill_ns: u128,
    alloc_ns: u128,
    max_images: u64,
}

impl Cache {
    fn new() -> Self {
        Self {
            prev: Vec::new(),
            cur: Vec::new(),
            started: false,
            hits: 0,
            misses: 0,
            images: 0,
            pixels: 0,
            bbox: 0,
            stroke_ns: 0,
            fill_ns: 0,
            alloc_ns: 0,
            max_images: 0,
        }
    }
}

pub fn set_scale(scale: f32) {
    SCALE.with(|c| c.set(scale));
    if scale == 0.0 {
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            // An empty cur means this frame baked nothing (a damage skip, or a rejected path).
            // Keep the images the last painted frame stored.
            if c.started && !c.cur.is_empty() {
                c.prev = std::mem::take(&mut c.cur);
            } else {
                c.cur.clear();
            }
            c.started = false;
        });
    }
}

fn scale() -> f32 {
    SCALE.with(|c| c.get())
}

#[cfg(test)]
fn cache_hits() -> u64 {
    CACHE.with(|c| c.borrow().hits)
}

fn begin_frame() {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if !c.started {
            c.cur.clear();
            c.started = true;
        }
    });
}

fn replay_hit(scene: &mut Scene, key: Key) -> bool {
    let found = CACHE.with(|c| {
        c.borrow().prev.iter().find(|b| b.key == key).map(|b| (b.parts.clone(), b.pixels, b.bbox))
    });
    let Some((parts, pixels, bbox)) = found else { return false };
    for (img, dest) in &parts {
        scene.image(img, *dest, 1.0);
    }
    remember(key, parts, pixels, bbox, true);
    true
}

fn publish(scene: &mut Scene, key: Key, parts: Vec<Part>, scale: f32, bbox: u64, bake_ns: u128, fill: bool) {
    let alloc_at = Instant::now();
    let mut stored = Vec::with_capacity(parts.len());
    let mut pixels = 0u64;
    for p in parts {
        if p.w <= 0 || p.h <= 0 { continue; }
        debug_assert_eq!(p.px.len(), (p.w * p.h) as usize);
        pixels += (p.w * p.h) as u64;
        let dest = Rect::new(p.x as f32 / scale, p.y as f32 / scale, p.w as f32 / scale, p.h as f32 / scale);
        let img = Arc::new(Image::new(p.w as u32, p.h as u32, p.px));
        scene.image(&img, dest, 1.0);
        stored.push((img, dest));
    }
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if fill { c.fill_ns += bake_ns; } else { c.stroke_ns += bake_ns; }
        c.alloc_ns += alloc_at.elapsed().as_nanos();
        c.max_images = c.max_images.max(stored.len() as u64);
    });
    remember(key, stored, pixels, bbox, false);
}

fn remember(key: Key, parts: Vec<(Arc<Image>, Rect)>, pixels: u64, bbox: u64, hit: bool) {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        c.images += parts.len() as u64;
        c.pixels += pixels;
        c.bbox += bbox;
        if hit { c.hits += 1; } else { c.misses += 1; }
        c.cur.push(Baked { key, parts, pixels, bbox });
    });
}

/// Open stroke. `false` means the caller should use `stroke_poly`.
pub fn stroke(scene: &mut Scene, pts: &[Point], color: Color, width: f32) -> bool {
    let scale = scale();
    if pts.len() < MIN_POINTS || !(scale > 0.0) || color.a() == 0 || !width.is_finite() {
        return false;
    }
    let Some(dev) = scaled(pts, scale) else { return false };
    let hw = (width * scale).max(1.0) * 0.5;
    let bb = bounds(&dev);
    let Some((x0, y0, x1, y1)) = pixel_box(bb[0] - hw, bb[1] - hw, bb[2] + hw, bb[3] + hw) else { return false };
    let (w, h) = (x1 - x0, y1 - y0);
    if !aligned(x0, y0, w, h, scale) { return false; }
    let n = (w as usize).saturating_mul(h as usize);
    if n == 0 || n > MAX_PIXELS { return false; }
    let key = key_of(1, pts, color.0, 0, width.to_bits(), scale);
    begin_frame();
    if replay_hit(scene, key) { return true; }
    let t = Instant::now();
    let parts = SCRATCH.with(|s| {
        let mut s = s.borrow_mut();
        prepare(&mut s, n);
        let pad = hw + 2.0;
        let limit2 = (hw + 0.55) * (hw + 0.55);
        for i in 0..dev.len() - 1 {
            let (a, b) = (dev[i], dev[i + 1]);
            let (minx, maxx) = (a.x.min(b.x) - pad, a.x.max(b.x) + pad);
            let (miny, maxy) = (a.y.min(b.y) - pad, a.y.max(b.y) + pad);
            let xa = (minx.floor() as i64).max(x0);
            let xb = ((maxx.ceil() as i64) + 1).min(x1);
            let ya = (miny.floor() as i64).max(y0);
            let yb = ((maxy.ceil() as i64) + 1).min(y1);
            for y in ya..yb {
                let py = y as f32 + 0.5;
                let row = ((y - y0) * w) as usize;
                for x in xa..xb {
                    let d2 = seg_d2(x as f32 + 0.5, py, a, b);
                    // Coverage is zero past hw + 0.5, so a farther sample cannot change the pixel.
                    if d2 < limit2 {
                        consider(&mut s, row + (x - x0) as usize, d2, true);
                    }
                }
            }
        }
        parts_from_stroke(&mut s, hw, color, x0, y0, w)
    });
    publish(scene, key, parts, scale, n as u64, t.elapsed().as_nanos(), false);
    true
}

/// Closed fill of `pts` (the caller closes it). `false` means use `fill_poly`.
pub fn fill(scene: &mut Scene, pts: &[Point], top: Color, bottom: Color) -> bool {
    let scale = scale();
    if pts.len() < MIN_POINTS || !(scale > 0.0) || (top.a() == 0 && bottom.a() == 0) {
        return false;
    }
    let Some(dev) = scaled(pts, scale) else { return false };
    let bb = bounds(&dev);
    let Some((x0, y0, x1, y1)) = pixel_box(bb[0], bb[1], bb[2], bb[3]) else { return false };
    let (w, h) = (x1 - x0, y1 - y0);
    if !aligned(x0, y0, w, h, scale) { return false; }
    let n = (w as usize).saturating_mul(h as usize);
    if n == 0 || n > MAX_PIXELS { return false; }
    let key = key_of(2, pts, top.0, bottom.0, 0, scale);
    begin_frame();
    if replay_hit(scene, key) { return true; }
    let t = Instant::now();
    let solid = top == bottom;
    // `vertical` stays false when the colours differ: that is the rasterizer's diagonal gradient.
    let vertical = solid;
    let inv_v = 1.0 / (bb[3] - bb[1]).max(1e-3);
    let inv_d = 1.0 / ((bb[2] - bb[0]) + (bb[3] - bb[1])).max(1e-3);
    let parts = SCRATCH.with(|s| {
        let mut s = s.borrow_mut();
        prepare(&mut s, n);
        let stamp = s.stamp;
        bucket_crossings(&mut s, &dev, y0, y1);
        for y in y0..y1 {
            let mut xs = std::mem::take(&mut s.buckets[(y - y0) as usize]);
            xs.sort_by(|a, b| a.total_cmp(b));
            fill_row(&mut s.inside, stamp, &xs, y, y0, x0, x1, w);
            s.buckets[(y - y0) as usize] = xs;
        }
        let pad = 2.0;
        let count = dev.len();
        for i in 0..count {
            let (a, b) = (dev[i], dev[(i + 1) % count]);
            let (minx, maxx) = (a.x.min(b.x) - pad, a.x.max(b.x) + pad);
            let (miny, maxy) = (a.y.min(b.y) - pad, a.y.max(b.y) + pad);
            let xa = (minx.floor() as i64).max(x0);
            let xb = ((maxx.ceil() as i64) + 1).min(x1);
            let ya = (miny.floor() as i64).max(y0);
            let yb = ((maxy.ceil() as i64) + 1).min(y1);
            for y in ya..yb {
                let py = y as f32 + 0.5;
                let row = ((y - y0) * w) as usize;
                for x in xa..xb {
                    let d2 = seg_d2(x as f32 + 0.5, py, a, b);
                    // Farther than the antialiased edge, the fill uses the inside bit alone.
                    if d2 <= 0.30 {
                        consider(&mut s, row + (x - x0) as usize, d2, false);
                    }
                }
            }
        }
        let mut parts = Vec::new();
        let width = w as usize;
        s.row.resize(width, 0);
        for y in y0..y1 {
            let row_i = ((y - y0) * w) as usize;
            for x in 0..width {
                let i = row_i + x;
                let d = if s.seen[i] == stamp { s.dist[i].sqrt() } else { f32::MAX };
                let inside = s.inside[i] == stamp;
                let cov = if d <= 0.51 {
                    let signed = if inside { -d } else { d };
                    (0.5 - signed).clamp(0.0, 1.0)
                } else if inside {
                    1.0
                } else {
                    0.0
                };
                s.row[x] = if cov <= 0.0 {
                    0
                } else {
                    let px = (x0 + x as i64) as f32 + 0.5;
                    let py = y as f32 + 0.5;
                    let col = if solid {
                        top
                    } else {
                        let t = if vertical { (py - bb[1]) * inv_v } else { ((px - bb[0]) + (py - bb[1])) * inv_d };
                        top.mix(bottom, t)
                    };
                    premul(col, cov)
                };
            }
            emit_row(&mut parts, &s.row, x0, y);
        }
        parts
    });
    publish(scene, key, parts, scale, n as u64, t.elapsed().as_nanos(), true);
    true
}

fn prepare(s: &mut Scratch, n: usize) {
    s.stamp = s.stamp.wrapping_add(1);
    if s.stamp == 0 {
        s.seen.fill(0);
        s.inside.fill(0);
        s.stamp = 1;
    }
    if s.seen.len() < n {
        s.seen.resize(n, 0);
        s.dist.resize(n, 0.0);
    }
    if s.inside.len() < n {
        s.inside.resize(n, 0);
    }
    s.touched.clear();
}

fn consider(s: &mut Scratch, i: usize, d: f32, record: bool) {
    if s.seen[i] != s.stamp {
        s.seen[i] = s.stamp;
        s.dist[i] = d;
        if record {
            s.touched.push(i as u32);
        }
    } else if d < s.dist[i] {
        s.dist[i] = d;
    }
}

fn parts_from_stroke(s: &mut Scratch, hw: f32, color: Color, x0: i64, y0: i64, w: i64) -> Vec<Part> {
    s.touched.sort_unstable();
    let mut parts = Vec::new();
    let mut run = Vec::new();
    let mut run_x = 0i64;
    let mut run_y = 0i64;
    let mut prev = u32::MAX;
    for k in 0..s.touched.len() {
        let i = s.touched[k];
        let cov = (0.5 - (s.dist[i as usize].sqrt() - hw)).clamp(0.0, 1.0);
        let p = if cov > 0.0 { premul(color, cov) } else { 0 };
        let x = x0 + (i as i64 % w);
        let y = y0 + (i as i64 / w);
        // A short gap is still empty coverage. Absorbing it cuts image count without changing pixels.
        let continues = p != 0 && !run.is_empty() && y == run_y && i > prev && i - prev <= 9;
        if continues {
            run.extend(std::iter::repeat_n(0, (i - prev - 1) as usize));
            run.push(p);
            prev = i;
            continue;
        }
        if !run.is_empty() {
            push_run(&mut parts, run_x, run_y, &run);
            run.clear();
        }
        if p == 0 {
            prev = u32::MAX;
            continue;
        }
        run_x = x;
        run_y = y;
        run.push(p);
        prev = i;
    }
    if !run.is_empty() {
        push_run(&mut parts, run_x, run_y, &run);
    }
    parts
}

/// Stack a row onto the previous rectangle when it is the same x and width.
/// shortcut: a row with several spans only stacks its last span, because earlier spans are no longer last. Upgrade when one shape emits tens of thousands of images.
fn push_run(parts: &mut Vec<Part>, x: i64, y: i64, row: &[u32]) {
    if row.is_empty() { return; }
    if let Some(last) = parts.last_mut() {
        if last.y + last.h == y && last.x == x && last.w == row.len() as i64 {
            last.px.extend_from_slice(row);
            last.h += 1;
            return;
        }
    }
    parts.push(Part { x, y, w: row.len() as i64, h: 1, px: row.to_vec() });
}

fn emit_row(parts: &mut Vec<Part>, row: &[u32], x0: i64, y: i64) {
    let mut x = 0usize;
    while x < row.len() {
        while x < row.len() && row[x] == 0 { x += 1; }
        if x >= row.len() { break; }
        let start = x;
        while x < row.len() && row[x] != 0 { x += 1; }
        push_run(parts, x0 + start as i64, y, &row[start..x]);
    }
}

fn key_of(kind: u64, pts: &[Point], a: u32, b: u32, width: u32, scale: f32) -> Key {
    let feed = |mut h: u64| {
        let mut mix = |x: u64| {
            h ^= x;
            h = h.wrapping_mul(0x100000001b3);
        };
        mix(kind);
        mix(pts.len() as u64);
        mix(a as u64);
        mix(b as u64);
        mix(width as u64);
        mix(scale.to_bits() as u64);
        for p in pts {
            mix(p.x.to_bits() as u64);
            mix(p.y.to_bits() as u64);
        }
        h
    };
    Key { a: feed(0xcbf29ce484222325), b: feed(0x84222325cbf29ce4) }
}

fn scaled(pts: &[Point], scale: f32) -> Option<Vec<Point>> {
    let mut out = Vec::with_capacity(pts.len());
    for p in pts {
        if !p.x.is_finite() || !p.y.is_finite() {
            return None;
        }
        out.push(Point::new(p.x * scale, p.y * scale));
    }
    Some(out)
}

fn bounds(pts: &[Point]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for p in pts {
        b[0] = b[0].min(p.x);
        b[1] = b[1].min(p.y);
        b[2] = b[2].max(p.x);
        b[3] = b[3].max(p.y);
    }
    b
}

/// The pixel range `Framebuffer::draw` visits for a device-space box, without the framebuffer clamp.
fn pixel_box(x0: f32, y0: f32, x1: f32, y1: f32) -> Option<(i64, i64, i64, i64)> {
    if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let (x0, y0) = (x0.floor() as i64 - 1, y0.floor() as i64 - 1);
    let (x1, y1) = (x1.ceil() as i64 + 1, y1.ceil() as i64 + 1);
    if x1 <= x0 || y1 <= y0 || x0 < -100_000 || y0 < -100_000 || x1 > 100_000 || y1 > 100_000 {
        return None;
    }
    Some((x0, y0, x1, y1))
}

fn aligned(x0: i64, y0: i64, w: i64, h: i64, scale: f32) -> bool {
    let whole = |v: f32| v.is_finite() && (v - v.round()).abs() < 1e-3;
    let (x, y) = (x0 as f32 / scale, y0 as f32 / scale);
    let (dw, dh) = (w as f32 / scale, h as f32 / scale);
    whole(x * scale) && whole(y * scale) && (dw * scale - w as f32).abs() < 1e-3 && (dh * scale - h as f32).abs() < 1e-3
}

fn seg_d2(px: f32, py: f32, a: Point, b: Point) -> f32 {
    let (vx, vy) = (b.x - a.x, b.y - a.y);
    let (wx, wy) = (px - a.x, py - a.y);
    let l2 = vx * vx + vy * vy;
    let t = if l2 > 0.0 { ((wx * vx + wy * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let (dx, dy) = (wx - vx * t, wy - vy * t);
    dx * dx + dy * dy
}

fn premul(col: Color, cov: f32) -> u32 {
    let a = col.alpha_f() * cov;
    let pa = (a * 255.0).round().clamp(0.0, 255.0) as u32;
    let ch = |c: u8| (c as f32 * a).round().clamp(0.0, 255.0) as u32;
    (pa << 24) | (ch(col.r()) << 16) | (ch(col.g()) << 8) | ch(col.b())
}

/// Same even-odd crossings as the rasterizer, grouped by scanline so a row does not walk every edge.
fn bucket_crossings(s: &mut Scratch, pts: &[Point], y0: i64, y1: i64) {
    let rows = (y1 - y0) as usize;
    s.buckets.resize(rows, Vec::new());
    for bucket in &mut s.buckets {
        bucket.clear();
    }
    let n = pts.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (pts[i], pts[j]);
        j = i;
        if !(a.y > b.y || b.y > a.y) {
            continue;
        }
        let (lo, hi) = if a.y < b.y { (a.y, b.y) } else { (b.y, a.y) };
        // Pixel centre `y + 0.5` lies in `[lo, hi)`, which is the rasterizer's strict `>` test.
        let mut ya = (lo - 0.5).ceil() as i64;
        let mut yb = (hi - 0.5).ceil() as i64;
        if ya < y0 { ya = y0; }
        if yb > y1 { yb = y1; }
        for y in ya..yb {
            let py = y as f32 + 0.5;
            let x = (b.x - a.x) * (py - a.y) / (b.y - a.y) + a.x;
            s.buckets[(y - y0) as usize].push(x);
        }
    }
}

fn fill_row(mark: &mut [u32], stamp: u32, xs: &[f32], y: i64, y0: i64, x0: i64, x1: i64, w: i64) {
    let row = ((y - y0) * w) as usize;
    let n = xs.len();
    // Spans where the number of crossings strictly to the right of the pixel centre is odd.
    for i in 0..=n {
        let hits = n - i;
        if hits.is_multiple_of(2) {
            continue;
        }
        let left = if i == 0 { f32::NEG_INFINITY } else { xs[i - 1] };
        let right = if i == n { f32::INFINITY } else { xs[i] };
        let mut xa = if left.is_finite() { (left - 0.5).ceil() as i64 } else { x0 };
        let mut xb = if right.is_finite() { (right - 0.5).ceil() as i64 } else { x1 };
        xa = xa.max(x0);
        xb = xb.min(x1);
        for x in xa..xb {
            mark[row + (x - x0) as usize] = stamp;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goodlookindri_shell::Framebuffer;

    fn wave(n: usize, y0: f32, amp: f32) -> Vec<Point> {
        (0..n)
            .map(|i| {
                let t = i as f32 / (n - 1) as f32;
                Point::new(8.0 + t * 144.0, y0 + (t * 18.0).sin() * amp)
            })
            .collect()
    }

    fn paint(scale: f32, draw: impl Fn(&mut Scene)) -> Vec<u32> {
        let mut scene = Scene::new();
        scene.fill_rect(Rect::new(0.0, 0.0, 160.0, 100.0), Color(0xff204060), Color(0xff204060), true);
        draw(&mut scene);
        let (w, h) = ((160.0 * scale).round() as usize, (100.0 * scale).round() as usize);
        let mut fb = Framebuffer::new(w, h);
        fb.clear(Color(0xff000000));
        fb.replay(&scene, scale);
        fb.pixels
    }

    fn delta(a: &[u32], b: &[u32]) -> i32 {
        a.iter().zip(b).map(|(p, q)| {
            let c = |s: u32, t: u32| (s as i32 - t as i32).abs();
            c(p >> 16, q >> 16).max(c(p >> 8 & 255, q >> 8 & 255)).max(c(p & 255, q & 255))
        }).max().unwrap_or(0)
    }

    fn assert_close(scale: f32, draw_slow: impl Fn(&mut Scene), draw_fast: impl Fn(&mut Scene)) {
        set_scale(0.0);
        let slow = paint(scale, draw_slow);
        set_scale(scale);
        let fast = paint(scale, &draw_fast);
        set_scale(0.0);
        let d = delta(&slow, &fast);
        // Premul quantization. Measured: <= 1 at scale 1 and 2, <= 2 at scale 0.25.
        let limit = if scale < 1.0 { 2 } else { 1 };
        assert!(d <= limit, "scale {scale}: max channel delta {d}");
        let hits = cache_hits();
        set_scale(scale);
        let again = paint(scale, &draw_fast);
        set_scale(0.0);
        assert_eq!(fast, again, "scale {scale}: a cache hit changed pixels");
        assert!(cache_hits() > hits, "scale {scale}: the second bake recomputed");
    }

    /// Opaque coverage is 0 or 1 almost everywhere. Those pixels must match; only the fringe may move by one.
    fn assert_opaque(scale: f32) {
        let pts = wave(80, 40.0, 12.0);
        set_scale(0.0);
        let slow = paint(scale, |s| { s.stroke_poly(pts.clone(), Color(0xffff8040), 7.0, false); });
        set_scale(scale);
        let fast = paint(scale, |s| { super::super::gfx::polyline(s, &pts, Color(0xffff8040), 7.0); });
        set_scale(0.0);
        assert!(delta(&slow, &fast) <= 1, "scale {scale}");
        // A pixel with its neighbours fully opaque, or fully background, is not on the fringe
        // where premul rounding can move one level.
        let w = (160.0 * scale).round() as usize;
        let h = slow.len() / w;
        let mut interior = 0;
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let at = |dx: i32, dy: i32| slow[(y as i32 + dy) as usize * w + (x as i32 + dx) as usize] & 0x00ff_ffff;
                let centre = at(0, 0);
                let solid = centre == 0x00ff_8040 || centre == 0x0020_4060;
                let same = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().all(|(dx, dy)| at(*dx, *dy) == centre);
                if solid && same && fast[y * w + x] != slow[y * w + x] {
                    interior += 1;
                }
            }
        }
        assert_eq!(interior, 0, "scale {scale}: an interior pixel changed");
    }

    #[test]
    fn baked_stroke_and_fill_match_the_sdf_within_one_level() {
        for scale in [1.0f32, 2.0, 0.25] {
            let pts = wave(80, 40.0, 12.0);
            assert_close(
                scale,
                |s| { s.stroke_poly(pts.clone(), Color(0x88ff8040), 6.0, false); },
                |s| { super::super::gfx::polyline(s, &pts, Color(0x88ff8040), 6.0); },
            );
            assert_close(
                scale,
                |s| {
                    let mut poly = pts.clone();
                    poly.push(Point::new(pts[pts.len() - 1].x, 90.0));
                    poly.push(Point::new(pts[0].x, 90.0));
                    s.fill_poly(poly, Color(0x6635c6f0), Color(0x1035c6f0));
                },
                |s| { super::super::gfx::fill_under(s, &pts, 90.0, Color(0x6635c6f0), Color(0x1035c6f0)); },
            );
            // The curve glow: one fill and four translucent strokes, stacked.
            assert_close(
                scale,
                |s| {
                    let mut poly = pts.clone();
                    poly.push(Point::new(pts[pts.len() - 1].x, 96.0));
                    poly.push(Point::new(pts[0].x, 96.0));
                    s.fill_poly(poly, Color(0x40ffffff), Color(0x10ffffff));
                    for (col, w) in [(0x14ffffff, 16.0), (0x24ffffff, 10.0), (0x48ffffff, 5.0), (0xa0ffffff, 2.4)] {
                        s.stroke_poly(pts.clone(), Color(col), w, false);
                    }
                },
                |s| {
                    super::super::gfx::fill_under(s, &pts, 96.0, Color(0x40ffffff), Color(0x10ffffff));
                    for (col, w) in [(0x14ffffff, 16.0), (0x24ffffff, 10.0), (0x48ffffff, 5.0), (0xa0ffffff, 2.4)] {
                        super::super::gfx::polyline(s, &pts, Color(col), w);
                    }
                },
            );
            assert_opaque(scale);
        }
    }

    #[test]
    fn a_short_path_stays_on_the_slow_command() {
        set_scale(1.0);
        let mut s = Scene::new();
        let pts = [Point::new(1.0, 1.0), Point::new(4.0, 3.0), Point::new(8.0, 1.0)];
        super::super::gfx::polyline(&mut s, &pts, Color(0xffffffff), 2.0);
        set_scale(0.0);
        assert!(s.cmds.iter().any(|c| matches!(c, openplugin::dri::goodlookindri::scene::Cmd::StrokePoly { .. })));
    }
}
