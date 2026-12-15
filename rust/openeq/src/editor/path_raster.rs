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
//!
//! A rounded clip is coverage 1 on the box inset by its radius. Runs baked while that box is set
//! are split on it, and [`lift_solid_clips`] draws the inside with no clip. The fringe stays under
//! the real clip, so the rounded corners do not change.

use openplugin::dri::goodlookindri::color::Color;
use openplugin::dri::goodlookindri::scene::{Cmd, Image, Point, Rect, Scene};
use std::cell::{Cell, RefCell};
use std::sync::Arc;

const MIN_POINTS: usize = 48;
const MAX_PIXELS: usize = 8_000_000;
/// Empty device pixels absorbed between ink runs so rows merge into fewer images.
const GAP: usize = 24;

#[derive(Clone, Copy)]
struct Inset {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
    sig: u64,
}

impl Inset {
    const NONE: Self = Self { x0: 0, y0: 0, x1: 0, y1: 0, sig: 0 };
}

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(0.0) };
    static INSET: Cell<Inset> = const { Cell::new(Inset::NONE) };
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::new());
    static CACHE: RefCell<Cache> = RefCell::new(Cache::new());
}

struct Scratch {
    dist: Vec<f32>,
    seen: Vec<u32>,
    inside: Vec<u32>,
    stamp: u32,
    row: Vec<u32>,
    /// Crossings for one scanline, indexed by device row minus `y0`.
    buckets: Vec<Vec<f32>>,
    /// Last stroke's distance field, reused by a narrower stroke over the same path.
    last_stroke: Option<LastStroke>,
}

#[derive(Clone, Copy)]
struct LastStroke {
    geom: Key,
    hw: f32,
    x0: i64,
    y0: i64,
    w: i64,
    h: i64,
    stamp: u32,
}

impl Scratch {
    fn new() -> Self {
        Self {
            dist: Vec::new(),
            seen: Vec::new(),
            inside: Vec::new(),
            stamp: 0,
            row: Vec::new(),
            buckets: Vec::new(),
            last_stroke: None,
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
}

struct Cache {
    prev: Vec<Baked>,
    cur: Vec<Baked>,
    started: bool,
    hits: u64,
}

impl Cache {
    fn new() -> Self {
        Self { prev: Vec::new(), cur: Vec::new(), started: false, hits: 0 }
    }
}

pub fn set_scale(scale: f32) {
    SCALE.with(|c| c.set(scale));
    if scale == 0.0 {
        INSET.with(|c| c.set(Inset::NONE));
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

/// Device pixels per point for the frame being painted, 0 outside a frame.
pub fn current_scale() -> f32 {
    scale()
}

/// Device box of a rounded clip where coverage is exactly 1, shrunk by one pixel.
/// `sig` is mixed into the bake key so a different clip does not reuse the split.
pub fn set_solid_clip(rect: Rect, radius: f32) {
    let scale = scale();
    let inset = if scale > 0.0 { inset_for(rect, radius, scale) } else { Inset::NONE };
    INSET.with(|c| c.set(inset));
}

pub fn clear_solid_clip() {
    INSET.with(|c| c.set(Inset::NONE));
}

fn inset_for(rect: Rect, radius: f32, scale: f32) -> Inset {
    if !rect.x.is_finite() || !rect.y.is_finite() || !rect.w.is_finite() || !rect.h.is_finite() || !radius.is_finite() {
        return Inset::NONE;
    }
    let hx = rect.w * 0.5 * scale;
    let hy = rect.h * 0.5 * scale;
    let r = (radius * scale).min(hx).min(hy).max(0.0);
    // shortcut: one pixel inside the coverage-1 box, tighten when that ring shows up in a profile.
    let slack = 1.0;
    let lim_x = hx - r - slack;
    let lim_y = hy - r - slack;
    if r < 0.5 || lim_x <= 0.0 || lim_y <= 0.0 {
        return Inset::NONE;
    }
    let cx = (rect.x + rect.w * 0.5) * scale;
    let cy = (rect.y + rect.h * 0.5) * scale;
    let x0 = (cx - lim_x - 0.5).ceil() as i64;
    let x1 = (cx + lim_x - 0.5).floor() as i64 + 1;
    let y0 = (cy - lim_y - 0.5).ceil() as i64;
    let y1 = (cy + lim_y - 0.5).floor() as i64 + 1;
    if x1 <= x0 || y1 <= y0 {
        return Inset::NONE;
    }
    let mut sig = 0x9e3779b97f4a7c15u64;
    for v in [x0, y0, x1, y1] {
        sig ^= v as u64;
        sig = sig.wrapping_mul(0x100000001b3);
    }
    Inset { x0, y0, x1, y1, sig: if sig == 0 { 1 } else { sig } }
}

/// Draw 1:1 images that sit fully inside a rounded clip's coverage-1 interior with that clip off.
/// Nested clips stay in order: only a clip with no clip inside it is rewritten, and a lifted
/// image remains under any clip that contains that one.
pub fn lift_solid_clips(scene: &mut Scene, scale: f32) {
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    let mut cmds = std::mem::take(&mut scene.cmds);
    let mut out = Vec::with_capacity(cmds.len());
    let mut i = 0;
    while i < cmds.len() {
        if let Cmd::ClipRound { rect, radius } = cmds[i]
            && radius * scale >= 0.5
            && let Some(end) = matching_pop(&cmds, i)
            && !cmds[i + 1..end].iter().any(|c| matches!(c, Cmd::ClipRound { .. }))
        {
            rewrite_clip(&mut out, &mut cmds, i + 1, end, rect, radius, scale);
            i = end + 1;
            continue;
        }
        out.push(std::mem::replace(&mut cmds[i], Cmd::PopClip));
        i += 1;
    }
    scene.cmds = out;
}

fn matching_pop(cmds: &[Cmd], start: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, cmd) in cmds.iter().enumerate().skip(start) {
        match cmd {
            Cmd::ClipRound { .. } => depth += 1,
            Cmd::PopClip => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn rewrite_clip(out: &mut Vec<Cmd>, cmds: &mut [Cmd], start: usize, end: usize, rect: Rect, radius: f32, scale: f32) {
    let clip = DevClip::new(rect, radius, scale);
    let mut held = Vec::new();
    for cmd in &mut cmds[start..end] {
        let cmd = std::mem::replace(cmd, Cmd::PopClip);
        if let Cmd::Image { ref img, dest, .. } = cmd
            && clip.holds(img, dest, scale)
        {
            flush_held(out, &mut held, rect, radius);
            out.push(cmd);
            continue;
        }
        held.push(cmd);
    }
    flush_held(out, &mut held, rect, radius);
}

fn flush_held(out: &mut Vec<Cmd>, held: &mut Vec<Cmd>, rect: Rect, radius: f32) {
    if held.is_empty() {
        return;
    }
    out.push(Cmd::ClipRound { rect, radius });
    out.append(held);
    out.push(Cmd::PopClip);
}

struct DevClip {
    cx: f32,
    cy: f32,
    hx: f32,
    hy: f32,
    r: f32,
}

impl DevClip {
    fn new(rect: Rect, radius: f32, scale: f32) -> Self {
        Self {
            cx: (rect.x + rect.w * 0.5) * scale,
            cy: (rect.y + rect.h * 0.5) * scale,
            hx: rect.w * 0.5 * scale,
            hy: rect.h * 0.5 * scale,
            r: radius * scale,
        }
    }

    /// True when every device pixel of a 1:1 blit is inside the coverage-1 box.
    fn holds(&self, img: &Image, dest: Rect, scale: f32) -> bool {
        let (x, y, w, h) = (dest.x * scale, dest.y * scale, dest.w * scale, dest.h * scale);
        let whole = |v: f32| (v - v.round()).abs() < 1e-3;
        if img.w == 0
            || img.h == 0
            || !(whole(x) && whole(y) && (w - img.w as f32).abs() < 1e-3 && (h - img.h as f32).abs() < 1e-3)
        {
            return false;
        }
        let (x0, y0) = (x.round() as i64, y.round() as i64);
        let (x1, y1) = (x0 + img.w as i64 - 1, y0 + img.h as i64 - 1);
        self.pixel(x0, y0) && self.pixel(x1, y0) && self.pixel(x0, y1) && self.pixel(x1, y1)
    }

    fn pixel(&self, x: i64, y: i64) -> bool {
        let r = self.r.min(self.hx).min(self.hy).max(0.0);
        if r < 0.5 {
            return false;
        }
        let qx = ((x as f32 + 0.5) - self.cx).abs() - (self.hx - r);
        let qy = ((y as f32 + 0.5) - self.cy).abs() - (self.hy - r);
        qx <= 0.0 && qy <= 0.0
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
    let found = CACHE.with(|c| c.borrow().prev.iter().find(|b| b.key == key).map(|b| b.parts.clone()));
    let Some(parts) = found else { return false };
    for (img, dest) in &parts {
        scene.image(img, *dest, 1.0);
    }
    remember(key, parts, true);
    true
}

fn publish(scene: &mut Scene, key: Key, parts: Vec<Part>, scale: f32) {
    let mut stored = Vec::with_capacity(parts.len());
    for p in parts {
        if p.w <= 0 || p.h <= 0 { continue; }
        debug_assert_eq!(p.px.len(), (p.w * p.h) as usize);
        let dest = Rect::new(p.x as f32 / scale, p.y as f32 / scale, p.w as f32 / scale, p.h as f32 / scale);
        let img = Arc::new(Image::new(p.w as u32, p.h as u32, p.px));
        scene.image(&img, dest, 1.0);
        stored.push((img, dest));
    }
    remember(key, stored, false);
}

fn remember(key: Key, parts: Vec<(Arc<Image>, Rect)>, hit: bool) {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if hit { c.hits += 1; }
        c.cur.push(Baked { key, parts });
    });
}

#[cfg(not(target_arch = "aarch64"))]
fn scan_segment_scalar(
    s: &mut Scratch,
    a: Point,
    b: Point,
    xa: i64,
    xb: i64,
    ya: i64,
    yb: i64,
    x0: i64,
    y0: i64,
    w: i64,
    limit2: f32,
) {
    for y in ya..yb {
        let py = y as f32 + 0.5;
        let row = ((y - y0) * w) as usize;
        for x in xa..xb {
            let d2 = seg_d2(x as f32 + 0.5, py, a, b);
            if d2 < limit2 {
                consider(s, row + (x - x0) as usize, d2);
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[allow(clippy::too_many_arguments)]
unsafe fn scan_segment_neon(
    s: &mut Scratch,
    a: Point,
    b: Point,
    xa: i64,
    xb: i64,
    ya: i64,
    yb: i64,
    x0: i64,
    y0: i64,
    w: i64,
    limit2: f32,
) {
    unsafe {
        use std::arch::aarch64::*;
        let (ax, ay) = (a.x, a.y);
        let (vx, vy) = (b.x - ax, b.y - ay);
        let l2 = vx * vx + vy * vy;
        if l2 <= 0.0 {
            for y in ya..yb {
                let py = y as f32 + 0.5;
                let row = ((y - y0) * w) as usize;
                for x in xa..xb {
                    let dx = x as f32 + 0.5 - ax;
                    let dy = py - ay;
                    let d2 = dx * dx + dy * dy;
                    if d2 < limit2 {
                        consider(s, row + (x - x0) as usize, d2);
                    }
                }
            }
            return;
        }
        let vax = vdupq_n_f32(ax);
        let vvx = vdupq_n_f32(vx);
        let vvy = vdupq_n_f32(vy);
        let vl2 = vdupq_n_f32(l2);
        let vlim = vdupq_n_f32(limit2);
        let vone = vdupq_n_f32(1.0);
        let vzero = vdupq_n_f32(0.0);
        let vfour = vdupq_n_f32(4.0);
        let offsets = vld1q_f32([0.5f32, 1.5, 2.5, 3.5].as_ptr());
        let weights = vld1q_u32([1u32, 2, 4, 8].as_ptr());
        let start = vaddq_f32(vdupq_n_f32(xa as f32), offsets);
        let x_end4 = xa + ((xb - xa) / 4) * 4;
        for y in ya..yb {
            let py = y as f32 + 0.5;
            let wy = py - ay;
            let vwy = vdupq_n_f32(wy);
            let row = ((y - y0) * w) as usize;
            let mut vpx = start;
            let mut idx = row + (xa - x0) as usize;
            let mut x = xa;
            while x < x_end4 {
                let wx = vsubq_f32(vpx, vax);
                let dot = vaddq_f32(vmulq_f32(wx, vvx), vmulq_f32(vwy, vvy));
                let t = vminq_f32(vmaxq_f32(vdivq_f32(dot, vl2), vzero), vone);
                let dx = vsubq_f32(wx, vmulq_f32(vvx, t));
                let dy = vsubq_f32(vwy, vmulq_f32(vvy, t));
                let d2 = vaddq_f32(vmulq_f32(dx, dx), vmulq_f32(dy, dy));
                let mask = vcgtq_f32(vlim, d2);
                let bits = vaddvq_u32(vandq_u32(mask, weights));
                if bits != 0 {
                    let mut vals = [0.0f32; 4];
                    vst1q_f32(vals.as_mut_ptr(), d2);
                    let mut m = bits;
                    while m != 0 {
                        let lane = m.trailing_zeros() as usize;
                        m &= m - 1;
                        consider(s, idx + lane, vals[lane]);
                    }
                }
                vpx = vaddq_f32(vpx, vfour);
                idx += 4;
                x += 4;
            }
            while x < xb {
                let d2 = seg_d2(x as f32 + 0.5, py, a, b);
                if d2 < limit2 {
                    consider(s, row + (x - x0) as usize, d2);
                }
                x += 1;
            }
        }
    }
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
    let geom = geom_key_of(1, pts, scale);
    let key = full_key_of(geom, color.0, 0, width.to_bits());
    begin_frame();
    if replay_hit(scene, key) { return true; }
    let parts = SCRATCH.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(ls) = s.last_stroke {
            if ls.geom == geom && ls.stamp == s.stamp && ls.hw >= hw {
                return parts_from_stroke_scan(&mut s, hw, color, ls.x0, ls.y0, ls.w, ls.h);
            }
        }
        prepare(&mut s, n);
        let limit2 = (hw + 0.55) * (hw + 0.55);
        let reach = hw + 0.55;
        for i in 0..dev.len() - 1 {
            let (a, b) = (dev[i], dev[i + 1]);
            let xa = ((a.x.min(b.x) - reach - 0.5 - 1e-3).ceil() as i64).max(x0);
            let xb = (((a.x.max(b.x) + reach - 0.5 + 1e-3).floor() as i64) + 1).min(x1);
            let ya = ((a.y.min(b.y) - reach - 0.5 - 1e-3).ceil() as i64).max(y0);
            let yb = (((a.y.max(b.y) + reach - 0.5 + 1e-3).floor() as i64) + 1).min(y1);
            #[cfg(target_arch = "aarch64")]
            {
                // SAFETY: NEON is available on aarch64.
                unsafe {
                    scan_segment_neon(&mut s, a, b, xa, xb, ya, yb, x0, y0, w, limit2);
                }
            }
            #[cfg(not(target_arch = "aarch64"))]
            {
                scan_segment_scalar(&mut s, a, b, xa, xb, ya, yb, x0, y0, w, limit2);
            }
        }
        let out = parts_from_stroke_scan(&mut s, hw, color, x0, y0, w, h);
        s.last_stroke = Some(LastStroke { geom, hw, x0, y0, w, h, stamp: s.stamp });
        out
    });
    publish(scene, key, parts, scale);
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
    let geom = geom_key_of(2, pts, scale);
    let key = full_key_of(geom, top.0, bottom.0, 0);
    begin_frame();
    if replay_hit(scene, key) { return true; }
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
        // Only pixels within half a pixel of an edge can be partially covered; the rest use
        // the inside bit alone. Those are the sole pixels whose distance is needed.
        let count = dev.len();
        for i in 0..count {
            let (a, b) = (dev[i], dev[(i + 1) % count]);
            let xa = ((a.x.min(b.x) - 1.0 - 1e-3).ceil() as i64).max(x0);
            let xb = (((a.x.max(b.x) + 1e-3).floor() as i64) + 1).min(x1);
            let ya = ((a.y.min(b.y) - 1.0 - 1e-3).ceil() as i64).max(y0);
            let yb = (((a.y.max(b.y) + 1e-3).floor() as i64) + 1).min(y1);
            for y in ya..yb {
                let py = y as f32 + 0.5;
                let row = ((y - y0) * w) as usize;
                for x in xa..xb {
                    let d2 = seg_d2(x as f32 + 0.5, py, a, b);
                    if d2 <= 0.25 {
                        consider(&mut s, row + (x - x0) as usize, d2);
                    }
                }
            }
        }
        let mut parts = Vec::new();
        let mut active: Vec<(i64, i64, usize)> = Vec::new();
        let mut next_active: Vec<(i64, i64, usize)> = Vec::new();
        let width = w as usize;
        s.row.resize(width, 0);
        for y in y0..y1 {
            next_active.clear();
            let row_i = ((y - y0) * w) as usize;
            let py = y as f32 + 0.5;
            let mut run_start: Option<usize> = None;
            let mut last_nz = 0usize;
            for x in 0..width {
                let i = row_i + x;
                let inside = s.inside[i] == stamp;
                let cov = if inside {
                    if s.seen[i] == stamp { (0.5 + s.dist[i].sqrt()).clamp(0.0, 1.0) } else { 1.0 }
                } else if s.seen[i] == stamp {
                    (0.5 - s.dist[i].sqrt()).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let p = if cov <= 0.0 {
                    0
                } else {
                    let px = (x0 + x as i64) as f32 + 0.5;
                    let col = if solid {
                        top
                    } else {
                        let t = if vertical { (py - bb[1]) * inv_v } else { ((px - bb[0]) + (py - bb[1])) * inv_d };
                        top.mix(bottom, t)
                    };
                    premul(col, cov)
                };
                s.row[x] = p;
                if p != 0 {
                    if run_start.is_none() {
                        run_start = Some(x);
                    }
                    last_nz = x + 1;
                } else if let Some(st) = run_start {
                    if x + 1 - last_nz > GAP {
                        add_run_split(&mut parts, &active, &mut next_active, x0 + st as i64, y, &s.row[st..last_nz]);
                        run_start = None;
                    }
                }
            }
            if let Some(st) = run_start {
                add_run_split(&mut parts, &active, &mut next_active, x0 + st as i64, y, &s.row[st..last_nz]);
            }
            std::mem::swap(&mut active, &mut next_active);
        }
        parts
    });
    publish(scene, key, parts, scale);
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
}

fn consider(s: &mut Scratch, i: usize, d: f32) {
    if s.seen[i] != s.stamp {
        s.seen[i] = s.stamp;
        s.dist[i] = d;
    } else if d < s.dist[i] {
        s.dist[i] = d;
    }
}

/// Cut a run where it crosses the solid clip box, then stack each piece on the active rectangle of that x and width.
fn add_run_split(parts: &mut Vec<Part>, active: &[(i64, i64, usize)], next: &mut Vec<(i64, i64, usize)>, x: i64, y: i64, row: &[u32]) {
    if row.is_empty() {
        return;
    }
    let inset = INSET.with(|c| c.get());
    if inset.x1 <= inset.x0 || y < inset.y0 || y >= inset.y1 {
        add_run(parts, active, next, x, y, row);
        return;
    }
    let end = x + row.len() as i64;
    let spans = [(x, end.min(inset.x0)), (x.max(inset.x0), end.min(inset.x1)), (x.max(inset.x1), end)];
    for (lo, hi) in spans {
        if lo >= hi {
            continue;
        }
        let a = (lo - x) as usize;
        let b = (hi - x) as usize;
        add_run(parts, active, next, lo, y, &row[a..b]);
    }
}

fn add_run(parts: &mut Vec<Part>, active: &[(i64, i64, usize)], next: &mut Vec<(i64, i64, usize)>, x: i64, y: i64, row: &[u32]) {
    if row.is_empty() {
        return;
    }
    let w = row.len() as i64;
    if let Some(&(_, _, idx)) = active.iter().find(|&&(ax, aw, _)| ax == x && aw == w) {
        let part = &mut parts[idx];
        debug_assert_eq!(part.y + part.h, y);
        part.px.extend_from_slice(row);
        part.h += 1;
        next.push((x, w, idx));
    } else {
        let idx = parts.len();
        parts.push(Part { x, y, w, h: 1, px: row.to_vec() });
        next.push((x, w, idx));
    }
}

fn parts_from_stroke_scan(s: &mut Scratch, hw: f32, color: Color, x0: i64, y0: i64, w: i64, h: i64) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut active: Vec<(i64, i64, usize)> = Vec::new();
    let mut next_active: Vec<(i64, i64, usize)> = Vec::new();
    let mut run: Vec<u32> = Vec::new();
    let mut run_x = 0i64;
    let af = color.alpha_f();
    let (cr, cg, cb) = (color.r() as f32, color.g() as f32, color.b() as f32);
    let lim2 = (hw + 0.55) * (hw + 0.55);
    let stamp = s.stamp;
    let width = w as usize;
    for row in 0..h {
        next_active.clear();
        let row_start = (row as usize) * width;
        let y = y0 + row;
        let mut last_nz: Option<usize> = None;
        for x in 0..width {
            let idx = row_start + x;
            let p = if s.seen[idx] == stamp {
                let d2 = s.dist[idx];
                if d2 <= lim2 {
                    let cov = (0.5 - (d2.sqrt() - hw)).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        let a = af * cov;
                        let pa = (a * 255.0).round() as u32;
                        let ch = |c: f32| (c * a).round() as u32;
                        (pa << 24) | (ch(cr) << 16) | (ch(cg) << 8) | ch(cb)
                    } else { 0 }
                } else { 0 }
            } else { 0 };
            if p != 0 {
                match last_nz {
                    Some(prev) if x - 1 - prev <= 9 => {
                        run.extend(std::iter::repeat_n(0, x - prev - 1));
                    }
                    _ => {
                        if !run.is_empty() {
                            add_run_split(&mut parts, &active, &mut next_active, run_x, y, &run);
                            run.clear();
                        }
                        run_x = x0 + x as i64;
                        last_nz = Some(x);
                        run.push(p);
                        continue;
                    }
                }
                run.push(p);
                last_nz = Some(x);
            } else if let Some(prev) = last_nz {
                if x - prev > 9 && !run.is_empty() {
                    add_run_split(&mut parts, &active, &mut next_active, run_x, y, &run);
                    run.clear();
                    last_nz = None;
                }
            }
        }
        if !run.is_empty() {
            add_run_split(&mut parts, &active, &mut next_active, run_x, y, &run);
            run.clear();
        }
        std::mem::swap(&mut active, &mut next_active);
    }
    parts
}

fn geom_key_of(kind: u64, pts: &[Point], scale: f32) -> Key {
    let feed = |mut h: u64| {
        let mut mix = |x: u64| {
            h ^= x;
            h = h.wrapping_mul(0x100000001b3);
        };
        mix(kind);
        mix(pts.len() as u64);
        mix(scale.to_bits() as u64);
        for p in pts {
            mix(p.x.to_bits() as u64);
            mix(p.y.to_bits() as u64);
        }
        h
    };
    Key { a: feed(0xcbf29ce484222325), b: feed(0x84222325cbf29ce4) }
}

fn full_key_of(geom: Key, a: u32, b: u32, width: u32) -> Key {
    let feed = |mut h: u64, seed: u64| {
        let mut mix = |x: u64| {
            h ^= x;
            h = h.wrapping_mul(0x100000001b3);
        };
        mix(seed);
        mix(a as u64);
        mix(b as u64);
        mix(width as u64);
        mix(INSET.with(|c| c.get().sig));
        h
    };
    Key { a: feed(geom.a, 0xcbf29ce484222325), b: feed(geom.b, 0x84222325cbf29ce4) }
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
    let pa = (a * 255.0).round() as u32;
    let ch = |c: u8| (c as f32 * a).round() as u32;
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
        let fast = paint(scale, |s| { super::stroke(s, &pts, Color(0xffff8040), 7.0); });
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
                |s| { super::stroke(s, &pts, Color(0x88ff8040), 6.0); },
            );
            assert_close(
                scale,
                |s| {
                    let mut poly = pts.clone();
                    poly.push(Point::new(pts[pts.len() - 1].x, 90.0));
                    poly.push(Point::new(pts[0].x, 90.0));
                    s.fill_poly(poly, Color(0x6635c6f0), Color(0x1035c6f0));
                },
                |s| {
                    let mut poly = pts.clone();
                    poly.push(Point::new(pts[pts.len() - 1].x, 90.0));
                    poly.push(Point::new(pts[0].x, 90.0));
                    super::fill(s, &poly, Color(0x6635c6f0), Color(0x1035c6f0));
                },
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
                    let mut poly = pts.clone();
                    poly.push(Point::new(pts[pts.len() - 1].x, 96.0));
                    poly.push(Point::new(pts[0].x, 96.0));
                    super::fill(s, &poly, Color(0x40ffffff), Color(0x10ffffff));
                    for (col, w) in [(0x14ffffff, 16.0), (0x24ffffff, 10.0), (0x48ffffff, 5.0), (0xa0ffffff, 2.4)] {
                        super::stroke(s, &pts, Color(col), w);
                    }
                },
            );
            assert_opaque(scale);
        }
    }

    fn raster(scale: f32, scene: &Scene) -> Vec<u32> {
        let (w, h) = ((160.0 * scale).round() as usize, (100.0 * scale).round() as usize);
        let mut fb = Framebuffer::new(w, h);
        fb.clear(Color(0xff000000));
        fb.replay(scene, scale);
        fb.pixels
    }

    fn unclipped_pixels(cmds: &[Cmd]) -> u64 {
        let mut depth = 0i32;
        let mut n = 0u64;
        for c in cmds {
            match c {
                Cmd::ClipRound { .. } => depth += 1,
                Cmd::PopClip => depth -= 1,
                Cmd::Image { img, .. } if depth == 0 => n += img.w as u64 * img.h as u64,
                _ => {}
            }
        }
        n
    }

    /// Bake with the clip still on the command, then the same bake split on the coverage-1 box and lifted.
    fn clipped_scene(scale: f32, shift: f32, solid: bool) -> Scene {
        set_scale(0.0);
        clear_solid_clip();
        set_scale(scale);
        let clip = Rect::new(24.0, 22.0, 110.0, 48.0);
        if solid {
            set_solid_clip(clip, 8.0);
        }
        let mut scene = Scene::new();
        scene.fill_rect(Rect::new(0.0, 0.0, 160.0, 100.0), Color(0xff204060), Color(0xff204060), true);
        scene.clip_round(clip, 8.0);
        let pts: Vec<_> = wave(80, 40.0, 16.0).into_iter().map(|p| Point::new(p.x + shift, p.y + shift * 0.5)).collect();
        let mut poly = pts.clone();
        poly.push(Point::new(pts[pts.len() - 1].x, 96.0));
        poly.push(Point::new(pts[0].x, 96.0));
        super::fill(&mut scene, &poly, Color(0x6635c6f0), Color(0x1035c6f0));
        super::stroke(&mut scene, &pts, Color(0x55ff8040), 10.0);
        super::stroke(&mut scene, &pts, Color(0xe0ff8040), 2.0);
        let corner = [
            Point::new(clip.x - 4.0 + shift, clip.y + 3.0),
            Point::new(clip.x + 14.0 + shift, clip.y + 1.0),
            Point::new(clip.x + 8.0 + shift, clip.y + 18.0),
        ];
        super::stroke(&mut scene, &corner, Color(0xffffcc00), 2.0);
        let (ox, oy) = ((79.0 * scale).round() as i64, (46.0 * scale).round() as i64);
        let inside = std::sync::Arc::new(Image::new(2, 2, vec![0x80ff00ff; 4]));
        scene.image(&inside, Rect::new(ox as f32 / scale, oy as f32 / scale, 2.0 / scale, 2.0 / scale), 0.5);
        let (cx, cy) = ((clip.x * scale).floor() as i64 - 2, (clip.y * scale).floor() as i64 - 2);
        let fringe = std::sync::Arc::new(Image::new(12, 12, vec![0xc0ff00aa; 144]));
        scene.image(&fringe, Rect::new(cx as f32 / scale, cy as f32 / scale, 12.0 / scale, 12.0 / scale), 0.7);
        scene.pop_clip();
        clear_solid_clip();
        set_scale(0.0);
        scene
    }

    #[test]
    fn rounded_clip_lift_matches_the_unmodified_bake() {
        for scale in [1.0f32, 2.0, 0.25] {
            for shift in [0.0f32, 7.0] {
                let slow = clipped_scene(scale, shift, false);
                let fast = clipped_scene(scale, shift, true);
                let unmodified = raster(scale, &slow);
                assert_eq!(unmodified, raster(scale, &fast), "scale {scale} shift {shift}: the split bake changed pixels");
                let mut lifted = fast.clone();
                lift_solid_clips(&mut lifted, scale);
                assert_eq!(unmodified, raster(scale, &lifted), "scale {scale} shift {shift}: lifting the inner box changed pixels");
                assert!(unclipped_pixels(&lifted.cmds) > 32, "scale {scale} shift {shift}: the inner box stayed clipped");
                let hits = cache_hits();
                let again = clipped_scene(scale, shift, true);
                assert!(cache_hits() > hits, "scale {scale} shift {shift}: the moved frame was rebaked");
                let mut lifted_again = again.clone();
                lift_solid_clips(&mut lifted_again, scale);
                assert_eq!(unmodified, raster(scale, &lifted_again), "scale {scale} shift {shift}: a cache hit changed pixels");
            }
        }
    }

    #[test]
    fn nested_and_sharp_clips_keep_their_fringe() {
        for scale in [1.0f32, 2.0, 0.25] {
            let mut nested = Scene::new();
            nested.fill_rect(Rect::new(0.0, 0.0, 160.0, 100.0), Color(0xff204060), Color(0xff204060), true);
            let outer = Rect::new(10.0, 10.0, 80.0, 60.0);
            let inner = Rect::new(18.0, 16.0, 40.0, 30.0);
            nested.clip_round(outer, 6.0);
            nested.clip_round(inner, 5.0);
            let (ox, oy) = ((inner.x * scale).round() as i64 - 4, (inner.y * scale).round() as i64 - 4);
            let (w, h) = (((inner.w * scale).round() as i64 + 8).max(1) as u32, ((inner.h * scale).round() as i64 + 8).max(1) as u32);
            let img = std::sync::Arc::new(Image::new(w, h, vec![0xa0ff2266; (w * h) as usize]));
            nested.image(&img, Rect::new(ox as f32 / scale, oy as f32 / scale, w as f32 / scale, h as f32 / scale), 0.8);
            nested.pop_clip();
            nested.pop_clip();
            let mut lifted = nested.clone();
            lift_solid_clips(&mut lifted, scale);
            assert_eq!(raster(scale, &nested), raster(scale, &lifted), "scale {scale}: a nested round clip changed");

            let mut sharp = Scene::new();
            sharp.fill_rect(Rect::new(0.0, 0.0, 160.0, 100.0), Color(0xff204060), Color(0xff204060), true);
            let rect = Rect::new(20.0, 20.0, 50.0, 40.0);
            sharp.clip_round(rect, 0.0);
            let (sx, sy) = ((rect.x * scale).floor() as i64 - 3, (rect.y * scale).floor() as i64 - 3);
            let edge = std::sync::Arc::new(Image::new(16, 16, vec![0xe000a0ff; 256]));
            sharp.image(&edge, Rect::new(sx as f32 / scale, sy as f32 / scale, 16.0 / scale, 16.0 / scale), 1.0);
            sharp.pop_clip();
            let mut lifted_sharp = sharp.clone();
            lift_solid_clips(&mut lifted_sharp, scale);
            assert_eq!(raster(scale, &sharp), raster(scale, &lifted_sharp), "scale {scale}: a square clip changed");
            assert_eq!(unclipped_pixels(&lifted_sharp.cmds), 0, "scale {scale}: a square clip lost its edge");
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
