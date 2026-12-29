//! The interactive EQ graph (port of Source/EQCurveComponent.{h,cpp}): the combined response (left and
//! right when routing differs, the two split streams while a band is split), each band's curve, the
//! all-pass phase trace, the nodes with their split stream nodes, the floating Q / monitor / slope /
//! remove controller, grab-to-peak, typed values, and every mouse and key action of the original.

use super::fmt;
use super::gfx::{self, Align, R};
use super::panels::{harmonics_on, HARM};
use super::theme::{self, alpha, brighter, mul_alpha};
use crate::dsp::response_model::{self as rm, FilterType, GraphSnapshot, StereoMode};
use crate::engine::{read_bands, BandState};
use crate::params::{band as bk, bp, g, hp, NUM_BANDS};
use crate::settings;
use openplugin::core::editor::Modifiers;
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Point, Scene};
use std::time::Instant;

const MIN_FREQ: f32 = 20.0;
const MAX_FREQ: f32 = 20000.0;
const HANDLE_RADIUS: f32 = 7.0;
const SPLIT_COLLAPSE_PX: f32 = 15.0;
const CURVE_POINTS: usize = 400;

fn split_tab_offset(selected: bool) -> f32 {
    (if selected { 9.0 } else { 7.5 }) + 6.5
}

pub fn range_db() -> f32 {
    settings::DISPLAY_RANGE_DB.load()
}
pub fn set_range_db(r: f32) {
    settings::DISPLAY_RANGE_DB.store(r.clamp(6.0, 30.0));
}
fn grid_step() -> f32 {
    if range_db() <= 12.0 {
        3.0
    } else {
        6.0
    }
}

pub fn frequency_to_x(f: f32, w: f32) -> f32 {
    let (lo, hi) = (MIN_FREQ.log10(), MAX_FREQ.log10());
    w * (f.clamp(MIN_FREQ, MAX_FREQ).log10() - lo) / (hi - lo)
}
pub fn x_to_frequency(x: f32, w: f32) -> f32 {
    let (lo, hi) = (MIN_FREQ.log10(), MAX_FREQ.log10());
    let t = (x / w).clamp(0.0, 1.0);
    10f32.powf(lo + t * (hi - lo))
}
pub fn db_to_y(db: f32, h: f32) -> f32 {
    let (mn, mx) = (-range_db(), range_db());
    h * (1.0 - (db.clamp(mn, mx) - mn) / (mx - mn))
}
pub fn y_to_db(y: f32, h: f32) -> f32 {
    let (mn, mx) = (-range_db(), range_db());
    let t = (y / h).clamp(0.0, 1.0);
    mx - t * (mx - mn)
}

fn whole_number(v: f32) -> f32 {
    let r = v.round();
    if r == 0.0 { 0.0 } else { r }
}

fn to_db(m: f64) -> f32 {
    if m > 0.0 && m.is_finite() {
        (20.0 * m.log10()) as f32
    } else {
        0.0
    }
}

/// A value floating over the curves, on a small translucent pill: `gap` right of `ax` (left of it
/// when that runs out of room), its top at `top`, and always inside `bounds`. Returns the pill.
pub fn readout(s: &mut Scene, bounds: R, ax: f32, top: f32, gap: f32, text: &str, size: f32, ink: C) -> R {
    let p = theme::get();
    let (w, h) = (gfx::text_width(text, size) + 10.0, size + 6.0);
    let (left, right) = (bounds.0 + 2.0, bounds.0 + bounds.2 - 2.0);
    let x = if ax + gap + w <= right { ax + gap } else { ax - gap - w };
    let x = x.clamp(left, (right - w).max(left));
    let y = top.clamp(bounds.1 + 2.0, (bounds.1 + bounds.3 - h - 2.0).max(bounds.1 + 2.0));
    let r = (x, y, w, h);
    gfx::fill_round(s, r, 3.0, p.popover_bg);
    gfx::stroke_round(s, r, 3.0, alpha(p.border_subtle, 0.8), 1.0);
    gfx::text(s, gfx::reduced(r, 5.0, 0.0), text, size, ink, Align::Left);
    r
}

/// What the graph asks the editor to do: write parameters (with undo), and the actions that live
/// outside the graph.
pub trait Ctx {
    fn v(&self, index: usize) -> f32;
    fn begin(&mut self, name: &str);
    fn set(&mut self, index: usize, value: f32);
    fn end(&mut self);
    fn remove_bands(&mut self, bands: &[usize]);
    fn copy_band(&mut self, band: usize);
    fn paste_band(&mut self, band: usize) -> Option<usize>;
    fn duplicate_band(&mut self, band: usize) -> Option<usize>;
    fn undo(&mut self);
    fn redo(&mut self);
    fn set_audition(&mut self, holding: bool, band: i32);
    fn set_tilt(&mut self, db_per_oct: f32);
    fn tilt(&self) -> f32;
    fn dyn_gain_db(&self, band: usize) -> f32;
    fn dyn_envelope_db(&self, band: usize) -> f32;
    fn dyn_threshold_db(&self, band: usize) -> f32;
    fn spectrum_source(&self) -> i32;
}

/// Events the editor handles after a mouse or key call.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The graph changed which bands are selected.
    Selected,
    BandMenu(usize, f32, f32),
    GrabToggle,
    TextEntry { band: usize, rect: R, text: String },
    PeakFor(f32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DragKind {
    Center,
    Transient,
    Tail,
}

#[derive(Clone, Copy, Default)]
struct Motion {
    log_f: f32,
    gain: f32,
    trans: f32,
    tail: f32,
    appear: f32,
    hover: f32,
    primed: bool,
}

pub struct Graph {
    pub rect: R,
    bands: [BandState; NUM_BANDS],
    any_solo: bool,
    /// The band the panels and one-band commands act on.
    pub selected: usize,
    /// Every selected band, `selected` among them; empty until one is chosen, which leaves `selected` alone.
    selection: Vec<usize>,
    dragging: Option<(usize, DragKind)>,
    drag_gesture: bool,
    down_pos: (f32, f32),
    origin_freq: [f32; NUM_BANDS],
    origin_gain: [f32; NUM_BANDS],
    origin_trans: f32,
    origin_tail: f32,
    drag_freq: f32,
    drag_gain: f32,
    drag_split: f32,
    float_drag: Option<(u8, usize, f32, f32)>,
    pub grab_armed: bool,
    grab_preview: bool,
    preview_hz: f32,
    preview_db: f32,
    hover_band: Option<usize>,
    hover_sat: Option<(usize, DragKind)>,
    cursor: Option<(f32, f32)>,
    last_right: Option<(Instant, f32, f32)>,
    motion: [Motion; NUM_BANDS],
    shown: Box<[[f32; CURVE_POINTS + 1]; 4]>,
    curve_primed: bool,
    right_shown: bool,
    split_shown: bool,
    last_curve_step: Option<Instant>,
    pub moving: bool,
    pub value_band: Option<usize>,
}

impl Default for Graph {
    fn default() -> Self {
        Self {
            rect: (0.0, 0.0, 1.0, 1.0),
            bands: [BandState::default(); NUM_BANDS],
            any_solo: false,
            selected: 0,
            selection: Vec::new(),
            dragging: None,
            drag_gesture: false,
            down_pos: (0.0, 0.0),
            origin_freq: [0.0; NUM_BANDS],
            origin_gain: [0.0; NUM_BANDS],
            origin_trans: 0.0,
            origin_tail: 0.0,
            drag_freq: 1000.0,
            drag_gain: 0.0,
            drag_split: 0.0,
            float_drag: None,
            grab_armed: false,
            grab_preview: false,
            preview_hz: 1000.0,
            preview_db: 0.0,
            hover_band: None,
            hover_sat: None,
            cursor: None,
            last_right: None,
            motion: [Motion::default(); NUM_BANDS],
            shown: Box::new([[0.0; CURVE_POINTS + 1]; 4]),
            curve_primed: false,
            right_shown: false,
            split_shown: false,
            last_curve_step: None,
            moving: false,
            value_band: None,
        }
    }
}

impl Graph {
    pub fn refresh(&mut self, values: &[f32]) {
        read_bands(values, &mut self.bands);
        self.any_solo = self.bands.iter().any(|b| b.active && b.solo);
    }

    fn audible(&self, i: usize) -> bool {
        let b = &self.bands[i];
        b.active && (!self.any_solo || b.solo)
    }
    fn visible(&self, i: usize) -> bool {
        let b = &self.bands[i];
        b.shown || b.active
    }
    fn drag_active(&self) -> bool {
        self.dragging.is_some() || self.float_drag.is_some()
    }
    fn w(&self) -> f32 {
        self.rect.2
    }
    fn h(&self) -> f32 {
        self.rect.3
    }
    fn local(&self, x: f32, y: f32) -> (f32, f32) {
        (x - self.rect.0, y - self.rect.1)
    }

    /// Eases nodes toward their values (60 ms) unless one is being dragged.
    pub fn step_motion(&mut self, dt: f32) {
        let dt = if dt.is_finite() { dt.clamp(0.0, 0.1) } else { 0.0 };
        let snap = self.drag_active();
        let ease = 1.0 - (-dt / 0.06).exp();
        let ease_state = 1.0 - (-dt / 0.08).exp();
        self.moving = false;
        for i in 0..NUM_BANDS {
            let b = self.bands[i];
            let visible = self.visible(i);
            let hover_target = if self.hover_band == Some(i) || self.dragging.map(|d| d.0) == Some(i) { 1.0 } else { 0.0 };
            let m = &mut self.motion[i];
            let targets = [b.frequency.max(1.0).ln(), b.gain_db, b.split_trans_db, b.split_tail_db];
            let mut shown = [m.log_f, m.gain, m.trans, m.tail];
            if !m.primed || !visible || snap {
                shown = targets;
                m.primed = true;
            } else {
                const DONE: [f32; 4] = [0.0005, 0.01, 0.01, 0.01];
                for k in 0..4 {
                    let d = targets[k] - shown[k];
                    if d.abs() <= DONE[k] {
                        shown[k] = targets[k];
                    } else {
                        shown[k] += d * ease;
                        self.moving = true;
                    }
                }
            }
            m.log_f = shown[0];
            m.gain = shown[1];
            m.trans = shown[2];
            m.tail = shown[3];
            if !visible {
                m.appear = 0.0;
                m.hover = 0.0;
                continue;
            }
            m.appear += (1.0 - m.appear) * ease_state;
            m.hover += (hover_target - m.hover) * ease_state;
            if m.appear > 0.995 {
                m.appear = 1.0;
            }
            if (hover_target - m.hover).abs() < 0.01 {
                m.hover = hover_target;
            }
            if m.appear < 1.0 || m.hover != hover_target {
                self.moving = true;
            }
        }
    }

    fn handle(&self, i: usize) -> (f32, f32) {
        let b = &self.bands[i];
        let m = &self.motion[i];
        let dragging = self.dragging.map(|d| d.0) == Some(i);
        let eased = m.primed && !self.drag_active();
        let f = if dragging { self.drag_freq } else if eased { m.log_f.exp() } else { b.frequency };
        let gn = if dragging { self.drag_gain } else if eased { m.gain } else { b.gain_db };
        let y = if rm::uses_gain(b.ty) { db_to_y(gn, self.h()) } else { db_to_y(0.0, self.h()) };
        (frequency_to_x(f, self.w()), y)
    }

    fn has_split_handles(&self, i: usize) -> bool {
        self.visible(i) && self.bands[i].split_on && rm::uses_gain(self.bands[i].ty)
    }

    fn stream_y(&self, i: usize, transient: bool) -> f32 {
        let b = &self.bands[i];
        let kind = if transient { DragKind::Transient } else { DragKind::Tail };
        let centre_dragged = self.dragging == Some((i, DragKind::Center));
        let stream_dragged = self.dragging == Some((i, kind));
        let m = &self.motion[i];
        let eased = m.primed && !self.drag_active();
        let gn = if centre_dragged { self.drag_gain } else if eased { m.gain } else { b.gain_db };
        let off = if stream_dragged {
            self.drag_split
        } else if eased {
            if transient { m.trans } else { m.tail }
        } else if transient {
            b.split_trans_db
        } else {
            b.split_tail_db
        };
        db_to_y(gn + off, self.h())
    }

    fn collapsed(&self, i: usize, transient: bool) -> bool {
        let kind = if transient { DragKind::Transient } else { DragKind::Tail };
        if self.dragging == Some((i, kind)) {
            return false;
        }
        (self.stream_y(i, transient) - self.handle(i).1).abs() < SPLIT_COLLAPSE_PX
    }

    fn stream_handle(&self, i: usize, transient: bool) -> (f32, f32) {
        let c = self.handle(i);
        if self.collapsed(i, transient) {
            let off = split_tab_offset(i == self.selected);
            return (c.0, if transient { c.1 - off } else { c.1 + off });
        }
        (c.0, self.stream_y(i, transient))
    }

    fn hit(&self, x: f32, y: f32) -> Option<(usize, DragKind)> {
        for i in 0..NUM_BANDS {
            if !self.has_split_handles(i) {
                continue;
            }
            let pt = self.stream_handle(i, true);
            let ps = self.stream_handle(i, false);
            let hits = |p: (f32, f32), transient: bool| {
                if self.collapsed(i, transient) {
                    (x - p.0).abs() <= 8.0 && (y - p.1).abs() <= 5.5
                } else {
                    ((x - p.0).powi(2) + (y - p.1).powi(2)).sqrt() <= 9.5
                }
            };
            let (ht, hs) = (hits(pt, true), hits(ps, false));
            if ht && hs {
                return Some((i, if y <= 0.5 * (pt.1 + ps.1) { DragKind::Transient } else { DragKind::Tail }));
            }
            if ht {
                return Some((i, DragKind::Transient));
            }
            if hs {
                return Some((i, DragKind::Tail));
            }
        }
        (0..NUM_BANDS).filter(|&i| self.visible(i)).find(|&i| {
            let p = self.handle(i);
            ((x - p.0).powi(2) + (y - p.1).powi(2)).sqrt() <= HANDLE_RADIUS + 4.0
        }).map(|i| (i, DragKind::Center))
    }

    fn split_solo(ctx: &dyn Ctx) -> i32 {
        (ctx.v(g::SPLIT_SOLO) as i32).clamp(0, 2)
    }

    fn any_split_audible(&self) -> bool {
        (0..NUM_BANDS).any(|i| self.audible(i) && self.bands[i].split_on)
    }

    fn legend_rect(&self, which: i32) -> R {
        let (tonal_w, trans_w, height, gap) = (62.0, 92.0, 20.0, 6.0);
        let right = self.w() - 12.0;
        if which == 2 {
            (right - tonal_w, 22.0, tonal_w, height)
        } else {
            (right - tonal_w - gap - trans_w, 22.0, trans_w, height)
        }
    }

    fn float_icon(&self, which: i32, handle: (f32, f32)) -> R {
        if self.has_split_handles(self.selected) {
            let on_right = handle.0 < 104.0;
            let x = if on_right { handle.0 + 26.0 + which as f32 * 22.0 } else { handle.0 - 26.0 - (3 - which) as f32 * 22.0 };
            return (x - 8.0, handle.1 - 8.0, 16.0, 16.0);
        }
        let x = handle.0 + (which - 1) as f32 * 24.0;
        (x - 8.0, handle.1 - 34.0, 16.0, 16.0)
    }

    fn free_slot(&self) -> Option<usize> {
        (0..NUM_BANDS).find(|&i| !self.bands[i].shown && !self.bands[i].active)
    }

    fn badge(mode: StereoMode) -> &'static str {
        match mode {
            StereoMode::Left => "L",
            StereoMode::Right => "R",
            StereoMode::Mid => "M",
            StereoMode::Side => "S",
            StereoMode::MidSide => "MS",
            StereoMode::Stereo => "",
        }
    }

    /// The combined response fill sits in the cached chassis layer when no bands are split.
    pub fn paint_response_fill(&mut self, s: &mut Scene, ctx: &dyn Ctx, snap: &GraphSnapshot) {
        if rm::has_mixed_routing(snap) || rm::has_split_bands(snap) {
            return;
        }
        let p = theme::get();
        let (ox, oy, w, h) = self.rect;
        let mut response = Vec::with_capacity(CURVE_POINTS + 1);
        for i in 0..=CURVE_POINTS {
            let x = w * i as f32 / CURVE_POINTS as f32;
            let f = x_to_frequency(x, w) as f64;
            let db = to_db(rm::total_magnitude(snap, f) as f64);
            response.push(Point::new(ox + x, oy + db_to_y(db, h)));
        }
        let _ = ctx;
        gfx::fill_under(s, &response, oy + h, alpha(p.curve, 0.25), alpha(p.curve, 0.03));
    }

    #[allow(clippy::too_many_lines)]
    pub fn paint(&mut self, s: &mut Scene, ctx: &dyn Ctx, snap: &GraphSnapshot) {
        let p = theme::get();
        let (ox, oy, w, h) = self.rect;
        let dark_well = ctx.spectrum_source() >= 3;
        let dark_ink = p.light && !dark_well;
        let ink = if dark_ink { p.scope_ink } else { C(0xffffffff) };
        let grid = if dark_ink { C(0xff2c363c) } else { C(0xff8faab3) };
        let pt = |x: f32, y: f32| Point::new(ox + x, oy + y);
        let mut decade = 10.0f32;
        while decade <= 10000.0 {
            for step in 1..=9 {
                let f = decade * step as f32;
                if f <= MIN_FREQ || f >= MAX_FREQ {
                    continue;
                }
                let a = if step == 1 { 0.16 } else if step == 2 || step == 5 { 0.07 } else { 0.03 };
                gfx::grid_vline(s, ox + frequency_to_x(f, w).floor(), oy, oy + h, alpha(grid, a));
            }
            decade *= 10.0;
        }
        let step = grid_step();
        let mut k = 1;
        while k as f32 * step < range_db() - 0.01 {
            for sgn in [1.0, -1.0] {
                gfx::grid_hline(s, ox, ox + w, oy + db_to_y(sgn * k as f32 * step, h).floor(), alpha(grid, 0.07));
            }
            k += 1;
        }
        gfx::grid_hline(s, ox, ox + w, oy + db_to_y(0.0, h).floor(), alpha(grid, 0.26));
        // Light panels: 0.6 of the dark grid ink measured 3.7:1 against the panel (below 4.5:1 for 10.5 px text).
        let label = if dark_ink { alpha(grid, 0.8) } else { alpha(grid, 0.6) };
        for f in [20.0f32, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0, 20000.0] {
            let x = frequency_to_x(f, w);
            let t = if f >= 1000.0 { format!("{}k", (f / 1000.0) as i32) } else { (f as i32).to_string() };
            let (left, al) = if f <= MIN_FREQ { (30.0, Align::Left) } else if f >= MAX_FREQ { (w - 40.0, Align::Right) } else { (x - 18.0, Align::Centre) };
            gfx::text(s, (ox + left, oy + 3.0, 36.0, 14.0), &t, 10.5, label, al);
            gfx::text(s, (ox + left, oy + h - 16.0, 36.0, 14.0), &t, 10.5, label, al);
        }
        let mut k = 1;
        while k as f32 * step < range_db() - 0.01 {
            for sgn in [1.0f32, -1.0] {
                let db = sgn * k as f32 * step;
                let y = db_to_y(db, h);
                gfx::text(s, (ox + 4.0, oy + y - 7.0, 28.0, 14.0), &format!("{}{}", if db > 0.0 { "+" } else { "" }, db as i32), 10.5, label, Align::Left);
            }
            k += 2;
        }
        gfx::text(s, (ox + 4.0, oy + db_to_y(0.0, h) - 7.0, 28.0, 14.0), "0", 10.5, label, Align::Left);

        // Curves, eased toward the response unless a node is dragged.
        let mixed = rm::has_mixed_routing(snap);
        let has_split = rm::has_split_bands(snap);
        let now = Instant::now();
        let cdt = self.last_curve_step.map(|t| now.duration_since(t).as_secs_f32().clamp(0.0, 0.1)).unwrap_or(0.0);
        self.last_curve_step = Some(now);
        let cease = if !self.curve_primed || self.drag_active() { 1.0 } else { 1.0 - (-cdt / 0.06).exp() };
        let mut motion = false;
        let mut response = Vec::with_capacity(CURVE_POINTS + 1);
        let mut right = Vec::new();
        let mut trans = Vec::new();
        let mut tail = Vec::new();
        for i in 0..=CURVE_POINTS {
            let x = w * i as f32 / CURVE_POINTS as f32;
            let f = x_to_frequency(x, w) as f64;
            let (db, rdb) = if mixed {
                let m = rm::response_matrix(snap, f);
                (to_db(m.ll.abs()), to_db(m.rr.abs()))
            } else {
                (to_db(rm::total_magnitude(snap, f) as f64), 0.0)
            };
            let prev = if self.curve_primed { self.shown[0][i] } else { db };
            let mut ease = |curve: usize, target: f32| {
                let sv = &mut self.shown[curve][i];
                let d = target - *sv;
                if d.abs() < 0.02 {
                    *sv = target;
                } else {
                    *sv += d * cease;
                    motion = true;
                }
                *sv
            };
            response.push(pt(x, db_to_y(ease(0, db), h)));
            if mixed {
                if !self.right_shown {
                    self.shown[1][i] = prev;
                }
                let v = {
                    let sv = &mut self.shown[1][i];
                    let d = rdb - *sv;
                    if d.abs() < 0.02 { *sv = rdb } else { *sv += d * cease; motion = true; }
                    *sv
                };
                right.push(pt(x, db_to_y(v, h)));
            }
            if has_split {
                let td = to_db(rm::split_transient_magnitude(snap, f) as f64);
                let sd = to_db(rm::split_tonal_magnitude(snap, f) as f64);
                if !self.split_shown {
                    self.shown[2][i] = prev;
                    self.shown[3][i] = prev;
                }
                for (curve, target, out) in [(2usize, td, &mut trans), (3, sd, &mut tail)] {
                    let sv = &mut self.shown[curve][i];
                    let d = target - *sv;
                    if d.abs() < 0.02 { *sv = target } else { *sv += d * cease; motion = true; }
                    out.push(pt(x, db_to_y(*sv, h)));
                }
            }
        }
        self.curve_primed = true;
        self.right_shown = mixed;
        self.split_shown = has_split;
        self.moving |= motion;

        let anchor = oy + db_to_y(0.0, h);
        let solo = if has_split { Self::split_solo(ctx) } else { 0 };
        let trans_dim = if solo == 2 { 0.3 } else { 1.0 };
        let tonal_dim = if solo == 1 { 0.3 } else { 1.0 };
        if has_split {
            for (path, col, dim) in [(&tail, p.split_tonal, tonal_dim), (&trans, p.split_trans, trans_dim)] {
                let strokes = [(alpha(col, 0.20 * dim), 5.0), (alpha(col, dim), 2.0)];
                if !gfx::curve_fill_strokes(s, path, anchor, alpha(col, 0.42 * dim), alpha(col, 0.07 * dim), &strokes) {
                    gfx::fill_under(s, path, anchor, alpha(col, 0.42 * dim), alpha(col, 0.07 * dim));
                    for &(sc, w) in &strokes {
                        gfx::polyline(s, path, sc, w);
                    }
                }
            }
        }
        for (i, band) in snap.bands.iter().enumerate() {
            if !band.audible || band.stage_count == 0 || rm::is_all_pass(band.ty) {
                continue;
            }
            if band.split_on {
                let mut bt = Vec::with_capacity(CURVE_POINTS + 1);
                let mut bs = Vec::with_capacity(CURVE_POINTS + 1);
                for k in 0..=CURVE_POINTS {
                    let x = w * k as f32 / CURVE_POINTS as f32;
                    let f = x_to_frequency(x, w) as f64;
                    let tm = rm::band_transient_magnitude(band, f, snap.sample_rate);
                    let sm = rm::band_tonal_magnitude(band, f, snap.sample_rate);
                    bt.push(pt(x, db_to_y(if tm > 1.0e-9 { to_db(tm) } else { -range_db() }, h)));
                    bs.push(pt(x, db_to_y(if sm > 1.0e-9 { to_db(sm) } else { -range_db() }, h)));
                }
                gfx::polyline(s, &bs, alpha(p.split_tonal, 0.45 * tonal_dim), 1.0);
                gfx::polyline(s, &bt, alpha(p.split_trans, 0.45 * trans_dim), 1.0);
                continue;
            }
            let mut path = Vec::with_capacity(CURVE_POINTS + 1);
            for k in 0..=CURVE_POINTS {
                let x = w * k as f32 / CURVE_POINTS as f32;
                let m = rm::band_magnitude(band, x_to_frequency(x, w) as f64, snap.sample_rate);
                path.push(pt(x, db_to_y(if m > 1.0e-9 { to_db(m) } else { -range_db() }, h)));
            }
            let col = theme::band_colour(i);
            if !gfx::curve_fill_strokes(s, &path, anchor, alpha(col, 0.10), alpha(col, 0.10), &[(alpha(col, 0.50), 1.0)]) {
                gfx::fill_under(s, &path, anchor, alpha(col, 0.10), alpha(col, 0.10));
                gfx::polyline(s, &path, alpha(col, 0.50), 1.0);
            }
        }
        if has_split {
            for which in 1..=2 {
                let r = self.legend_rect(which);
                let r = (ox + r.0, oy + r.1, r.2, r.3);
                let col = if which == 1 { p.split_trans } else { p.split_tonal };
                let soloed = solo == which;
                gfx::fill_round(s, r, r.3 * 0.5, if soloed { col } else { p.popover_bg });
                gfx::stroke_round(s, r, r.3 * 0.5, if soloed { brighter(col, 0.3) } else { alpha(col, 0.55) }, 1.0);
                gfx::ellipse(s, (r.0 + 8.0, r.1 + r.3 * 0.5 - 3.5, 7.0, 7.0), if soloed { C(0xff0b0f11) } else { col });
                gfx::text(s, (r.0 + 20.0, r.1, r.2 - 28.0, r.3), if which == 1 { "TRANSIENT" } else { "TONAL" }, 10.0, if soloed { C(0xff0b0f11) } else { theme::accent_text(col, 0.0) }, Align::Left);
            }
        } else {
            gfx::polyline(s, &response, alpha(p.curve, 0.08), 16.0);
            gfx::polyline(s, &response, alpha(p.curve, 0.14), 10.0);
            gfx::polyline(s, &response, alpha(p.curve, 0.28), 5.0);
            gfx::polyline(s, &response, brighter(p.curve, 0.15), 2.4);
            if mixed {
                gfx::polyline(s, &right, alpha(C(0xffef5f5f), 0.9), 1.6);
            }
        }
        if snap.bands.iter().any(|b| b.audible && rm::is_all_pass(b.ty)) {
            let mut phase_path = Vec::with_capacity(CURVE_POINTS + 1);
            for i in 0..=CURVE_POINTS {
                let x = w * i as f32 / CURVE_POINTS as f32;
                let f = x_to_frequency(x, w) as f64;
                let mut ph = 0.0;
                for b in snap.bands.iter().filter(|b| b.audible && rm::is_all_pass(b.ty)) {
                    for st in &b.stages[..b.stage_count] {
                        ph += rm::stage_phase(st, f, snap.sample_rate);
                    }
                }
                let wrapped = ph.sin().atan2(ph.cos()) as f32;
                phase_path.push(pt(x, h * (0.5 - wrapped / std::f32::consts::TAU)));
            }
            gfx::polyline(s, &phase_path, alpha(C(0xffffc46b), 0.9), 1.2);
            gfx::text(s, (ox + w - 58.0, oy + 46.0, 50.0, 12.0), "PHASE", 10.0, alpha(C(0xffffc46b), 0.9), Align::Right);
        }

        // Nodes and the readouts over them stay inside the graph; the curves were clipped by the
        // caller's curve clip while they baked.
        s.clip_round(gfx::rect(self.rect), 4.0);
        let mut later: Vec<(f32, f32, f32, String, f32, C)> = Vec::new();
        for i in 0..NUM_BANDS {
            if !self.visible(i) {
                continue;
            }
            let pos = self.handle(i);
            let audible = self.audible(i);
            let mut col = theme::band_colour(i);
            if !audible {
                col = alpha(col, 0.45);
            }
            let selected = i == self.selected;
            let b = self.bands[i];
            let m = self.motion[i];
            let radius = ((if selected { 9.0 } else { 7.5 }) + 1.5 * m.hover) * (0.35 + 0.65 * m.appear);
            col = mul_alpha(col, 0.3 + 0.7 * m.appear);
            if self.has_split_handles(i) {
                for transient in [false, true] {
                    let kind = if transient { DragKind::Transient } else { DragKind::Tail };
                    let sp = self.stream_handle(i, transient);
                    let dragged = self.dragging == Some((i, kind));
                    let hot = dragged || self.hover_sat == Some((i, kind));
                    let dim = if audible { if transient { trans_dim } else { tonal_dim } } else { 0.45 };
                    let base = if transient { p.split_trans } else { p.split_tonal };
                    let scol = mul_alpha(if hot { brighter(base, 0.35) } else { base }, dim);
                    if self.collapsed(i, transient) {
                        let half = if hot { 6.5 } else { 5.5 };
                        let dir = if transient { -1.0 } else { 1.0 };
                        let tri = vec![pt(sp.0 - half, sp.1 - dir * 3.5), pt(sp.0 + half, sp.1 - dir * 3.5), pt(sp.0, sp.1 + dir * 3.5)];
                        s.stroke_poly(tri.clone(), C(0xff0b0f11), 2.5, true);
                        s.fill_poly(tri, scol, scol);
                    } else {
                        let r = if hot { 6.5 } else { 5.5 };
                        gfx::line(s, ox + pos.0, oy + pos.1, ox + sp.0, oy + sp.1, mul_alpha(scol, 0.7), 1.5);
                        gfx::ellipse(s, gfx::circle_r(ox + sp.0, oy + sp.1, r + 1.5), C(0xff0b0f11));
                        gfx::ellipse(s, gfx::circle_r(ox + sp.0, oy + sp.1, r), scol);
                    }
                    if hot {
                        let off = if dragged { self.drag_split } else if transient { b.split_trans_db } else { b.split_tail_db };
                        let t = format!("{}{} dB", if transient { "TRANSIENT  " } else { "TONAL  " }, fmt::gain_db(b.gain_db + off));
                        later.push((ox + sp.0, oy + sp.1 - 8.0, 13.0, t, 10.5, theme::accent_text(base, 0.2)));
                    }
                }
            }
            let mut glow = m.hover * 0.25;
            if selected {
                glow += 0.09;
            }
            if b.dynamic && audible && rm::supports_dynamics(b.ty) {
                glow += (ctx.dyn_gain_db(i).abs() / 6.0).min(1.2);
            }
            let (cx, cy) = (ox + pos.0, oy + pos.1);
            for ring in (1..=2).rev() {
                let e = ring as f32 * (if selected { 3.0 } else { 2.2 }) * (1.0 + glow);
                gfx::ellipse(s, gfx::circle_r(cx, cy, radius + e), mul_alpha(col, (if selected { 0.16 } else { 0.08 }) * (1.0 + 0.6 * glow) / ring as f32));
            }
            gfx::ellipse(s, gfx::circle_r(cx, cy + 1.5, radius), alpha(C(0xff000000), if audible { 0.5 } else { 0.3 }));
            if audible {
                s.fill_ellipse_radial(gfx::rect(gfx::circle_r(cx, cy, radius)), openplugin::dri::goodlookindri::scene::Stops::two(brighter(col, 0.7), theme::darker(col, 0.6)), Point::new(cx - radius * 0.35, cy - radius * 0.45));
                gfx::stroke_ellipse(s, gfx::circle_r(cx, cy, radius), alpha(C(0xff0b0f11), 0.7), 1.0);
            } else {
                // Bypassed or soloed out: a hollow ring, so on and off read apart at a glance.
                gfx::ellipse(s, gfx::circle_r(cx, cy, radius), if dark_ink { p.scope_fill } else { p.graph_background });
                gfx::stroke_ellipse(s, gfx::circle_r(cx, cy, radius - 0.75), mul_alpha(col, 1.6), 1.5);
            }
            if self.is_selected(i) {
                gfx::stroke_ellipse(s, gfx::circle_r(cx, cy, radius + 3.0), alpha(ink, 0.95), 1.25);
            }
            if settings::show_band_numbers() {
                gfx::text(s, gfx::circle_r(cx, cy, radius), &(i + 1).to_string(), if selected { 10.5 } else { 9.5 }, if audible { alpha(C(0xff0b0f11), 0.95) } else { mul_alpha(col, 1.6) }, Align::Centre);
            }
            if harmonics_on(|k| ctx.v(k), hp(i, 0)) {
                // At the node's upper left: the stereo badge has the upper right, the split nodes above and below.
                let d = (radius + 3.0) * std::f32::consts::FRAC_1_SQRT_2;
                gfx::ellipse(s, gfx::circle_r(cx - d, cy - d, 4.0), C(0xff0b0f11));
                gfx::ellipse(s, gfx::circle_r(cx - d, cy - d, 2.75), if audible { HARM } else { alpha(HARM, 0.45) });
            }
            let badge = Self::badge(b.stereo_mode);
            if !badge.is_empty() {
                gfx::text(s, (cx + radius - 2.0, cy - radius - 10.0, 16.0, 12.0), badge, 9.0, col, Align::Left);
            }
            if selected && b.dynamic && audible && rm::supports_dynamics(b.ty) {
                let off = ctx.dyn_gain_db(i);
                if rm::uses_gain(b.ty) && off.abs() > 0.05 {
                    let st = if self.dragging.map(|d| d.0) == Some(i) { self.drag_gain } else { b.gain_db };
                    let y = oy + db_to_y((st + off).clamp(-range_db(), range_db()), h);
                    gfx::line(s, cx, cy, cx, y, alpha(col, 0.95), 1.0);
                    gfx::stroke_ellipse(s, (cx - 4.0, y - 4.0, 8.0, 8.0), alpha(col, 0.95), 1.2);
                }
                let t = format!("E {:.0}  T {:.0}  R {:.1}  G {:.0}", whole_number(ctx.dyn_envelope_db(i)), whole_number(ctx.dyn_threshold_db(i)), b.dyn_range_db, whole_number(off));
                later.push((cx, cy - 18.0, 14.0, t, 10.0, p.text_bright));
            }
        }
        // After every node, so no later node covers a readout.
        for (x, top, gap, t, size, col) in later {
            readout(s, self.rect, x, top, gap, &t, size, col);
        }

        let floating = settings::floating_controller();
        if self.visible(self.selected) && !self.grab_preview && floating != 2 {
            let b = self.bands[self.selected];
            let pos = self.handle(self.selected);
            for which in 0..4 {
                if (which == 0 && !rm::uses_q(b.ty)) || (which == 2 && !rm::uses_slope(b.ty)) || (which == 3 && !settings::show_floating_remove_button()) || (floating == 1 && which != 1) {
                    continue;
                }
                let r = self.float_icon(which, pos);
                let r = (ox + r.0, oy + r.1, r.2, r.3);
                gfx::ellipse(s, r, p.popover_bg);
                let active = self.float_drag.map(|f| f.0 as i32) == Some(which + 1);
                gfx::stroke_ellipse(s, r, alpha(theme::band_colour(self.selected), if active { 1.0 } else { 0.7 }), if active { 1.5 } else { 1.2 });
                gfx::text(s, r, ["Q", "H", "S", "X"][which as usize], 9.0, p.text_bright, Align::Centre);
            }
        }
        if self.grab_preview {
            let (x, y) = (ox + frequency_to_x(self.preview_hz, w), oy + db_to_y(self.preview_db, h));
            gfx::stroke_ellipse(s, (x - 8.0, y - 8.0, 16.0, 16.0), alpha(ink, 0.92), 1.5);
            readout(s, self.rect, x, y - 18.0, 10.0, &format!("{}  {}", fmt::frequency_with_note(self.preview_hz), fmt::gain_db(self.preview_db)), 11.0, p.text_bright);
        }
        let info = self.hover_band.or(if settings::show_selected_band_info() { Some(self.selected) } else { None });
        if let Some(ib) = info {
            if self.dragging.is_none() && self.hover_sat.is_none() && self.visible(ib) && !self.grab_preview {
                let b = self.bands[ib];
                let pos = self.handle(ib);
                let mut t = fmt::frequency_with_note(b.frequency);
                if rm::uses_gain(b.ty) {
                    t += &format!("  {} dB", fmt::gain_db(b.gain_db));
                }
                readout(s, self.rect, ox + pos.0, oy + pos.1 + 6.0, 12.0, &t, 10.5, p.text_bright);
            }
        }
        if let Some((cx, cy)) = self.cursor {
            if settings::show_cursor_axes() && self.dragging.is_none() {
                gfx::vline(s, ox + cx, oy, oy + h, alpha(ink, 0.22));
                gfx::hline(s, oy + cy, ox, ox + w, alpha(ink, 0.22));
                let t = format!("{}  {} dB", fmt::frequency_with_note(x_to_frequency(cx, w)), fmt::gain_db(y_to_db(cy, h)));
                readout(s, self.rect, ox + cx, oy + cy - 20.0, 10.0, &t, 10.0, p.text_bright);
            }
        }
        if let (Some((band, DragKind::Center)), true) = (self.dragging, self.drag_gesture) {
            let (x, y) = (ox + frequency_to_x(self.drag_freq, w), oy + db_to_y(self.drag_gain, h));
            let mut t = fmt::frequency_with_note(self.drag_freq);
            if rm::uses_gain(self.bands[band].ty) {
                t += &format!("  {} dB", fmt::gain_db(self.drag_gain));
            }
            readout(s, self.rect, x, y - 26.0, 12.0, &t, 11.0, p.text_bright);
        }
        s.pop_clip();
    }

    /// Whether band `i` is selected: what Delete removes and a drag moves, and what the editor marks.
    pub fn is_selected(&self, i: usize) -> bool {
        i == self.selected || self.selection.contains(&i)
    }

    /// Selects band `i` and no other.
    pub fn select_only(&mut self, i: usize) {
        self.selected = i;
        self.selection = vec![i];
    }

    /// Leaves only `selected`, as a band nobody chose.
    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    fn select(&mut self, i: usize, ev: &mut Vec<Event>) {
        self.select_only(i);
        ev.push(Event::Selected);
    }

    pub fn mouse_down(&mut self, ctx: &mut dyn Ctx, x: f32, y: f32, mods: Modifiers, right: bool, ev: &mut Vec<Event>) {
        let (x, y) = self.local(x, y);
        self.down_pos = (x, y);
        if !right && self.click_legend(ctx, x, y) {
            return;
        }
        let hit = self.hit(x, y);
        if right {
            if let Some((band, kind)) = hit {
                match kind {
                    DragKind::Transient | DragKind::Tail => {
                        let t = kind == DragKind::Transient;
                        ctx.begin(if t { "Reset Transient Gain" } else { "Reset Tail Gain" });
                        ctx.set(bp(band, if t { bk::SPLIT_TRANS } else { bk::SPLIT_TAIL }), 0.0);
                        ctx.end();
                        return;
                    }
                    DragKind::Center => {}
                }
                if (mods.ctrl || mods.command) && settings::ctrl_right_click_deletes_band() {
                    self.select(band, ev);
                    self.remove_selected(ctx);
                    return;
                }
                self.select(band, ev);
                ev.push(Event::BandMenu(band, self.rect.0 + x, self.rect.1 + y));
                return;
            }
            if settings::double_right_click_grab() {
                let now = Instant::now();
                match self.last_right {
                    Some((t, px, py)) if now.duration_since(t).as_millis() < 450 && ((x - px).powi(2) + (y - py).powi(2)).sqrt() < 12.0 => {
                        self.last_right = None;
                        ev.push(Event::GrabToggle);
                    }
                    _ => self.last_right = Some((now, x, y)),
                }
            }
            return;
        }
        if mods.alt {
            if let Some((band, _)) = hit {
                ctx.set_audition(true, band as i32);
                self.select(band, ev);
                return;
            }
        }
        if self.grab_armed && hit.is_none() {
            ev.push(Event::PeakFor(x_to_frequency(x, self.w())));
            self.preview_db = 0.0;
            self.grab_preview = true;
            return;
        }
        let floating = settings::floating_controller();
        if self.visible(self.selected) && floating != 2 {
            let b = self.bands[self.selected];
            let pos = self.handle(self.selected);
            for which in 0..4 {
                if floating == 1 && which != 1 {
                    continue;
                }
                let r = gfx::expanded(self.float_icon(which, pos), 3.0);
                if which == 3 {
                    if !settings::show_floating_remove_button() || !gfx::inside(r, x, y) {
                        continue;
                    }
                    self.selection = vec![self.selected];
                    self.remove_selected(ctx);
                    return;
                }
                if (which == 0 && !rm::uses_q(b.ty)) || (which == 2 && !rm::uses_slope(b.ty)) || !gfx::inside(r, x, y) {
                    continue;
                }
                let sel = self.selected;
                match which {
                    0 => {
                        self.float_drag = Some((1, sel, y, b.q));
                        ctx.begin("Adjust Q");
                    }
                    2 => {
                        self.float_drag = Some((2, sel, y, ctx.v(bp(sel, bk::SLOPE_N))));
                        ctx.begin("Adjust Slope");
                    }
                    _ => {
                        self.float_drag = Some((3, sel, y, 0.0));
                        ctx.set_audition(true, sel as i32);
                    }
                }
                return;
            }
        }
        if let Some((band, kind)) = hit {
            // A band removed since it was selected must not be dragged along unseen.
            let bands = &self.bands;
            self.selection.retain(|&i| bands[i].shown || bands[i].active);
            if kind != DragKind::Center || !(mods.shift || self.selection.contains(&band)) {
                self.selection.clear();
            }
            if !self.selection.contains(&band) {
                self.selection.push(band);
            }
            self.selected = band;
            ev.push(Event::Selected);
            self.dragging = Some((band, kind));
            for i in 0..NUM_BANDS {
                self.origin_freq[i] = self.bands[i].frequency;
                self.origin_gain[i] = self.bands[i].gain_db;
            }
            self.origin_trans = self.bands[band].split_trans_db;
            self.origin_tail = self.bands[band].split_tail_db;
            self.drag_freq = self.origin_freq[band];
            self.drag_gain = self.origin_gain[band];
            self.drag_split = match kind {
                DragKind::Transient => self.origin_trans,
                DragKind::Tail => self.origin_tail,
                DragKind::Center => 0.0,
            };
            ctx.begin(match kind {
                DragKind::Transient => "Edit Transient Gain",
                DragKind::Tail => "Edit Tail Gain",
                DragKind::Center => "Edit Band",
            });
            self.drag_gesture = true;
        }
    }

    pub fn set_peak(&mut self, hz: f32) {
        self.preview_hz = hz;
    }

    pub fn mouse_drag(&mut self, ctx: &mut dyn Ctx, x: f32, y: f32, mods: Modifiers) {
        let (x, y) = self.local(x, y);
        if let Some((kind, band, start_y, start)) = self.float_drag {
            let dy = start_y - y;
            let scale = if mods.shift { 0.25 } else { 1.0 };
            if kind == 1 {
                ctx.set(bp(band, bk::Q), (start * 2f32.powf(scale * dy / 60.0)).clamp(0.025, 40.0));
            } else if kind == 2 {
                ctx.set(bp(band, bk::SLOPE_N), (start + scale * dy / 300.0).clamp(0.0, 1.0));
            }
            return;
        }
        if self.grab_preview {
            self.preview_db = y_to_db(y, self.h()).clamp(-30.0, 30.0);
            return;
        }
        let Some((band, kind)) = self.dragging else { return };
        if !self.drag_gesture {
            return;
        }
        let (w, h) = (self.w(), self.h());
        if kind != DragKind::Center {
            let transient = kind == DragKind::Transient;
            let mut delta = y_to_db(y, h) - y_to_db(self.down_pos.1, h);
            if mods.shift {
                delta *= 0.15;
            }
            self.drag_split = ((if transient { self.origin_trans } else { self.origin_tail }) + delta).clamp(-30.0, 30.0);
            ctx.set(bp(band, if transient { bk::SPLIT_TRANS } else { bk::SPLIT_TAIL }), self.drag_split);
            return;
        }
        let mut nf = x_to_frequency(x, w);
        let mut ng = y_to_db(y, h);
        if mods.shift {
            nf = self.origin_freq[band] + 0.15 * (nf - self.origin_freq[band]);
            ng = self.origin_gain[band] + 0.15 * (ng - self.origin_gain[band]);
        }
        let ratio = if self.origin_freq[band] > 1.0 { nf / self.origin_freq[band] } else { 1.0 };
        let gd = ng - self.origin_gain[band];
        self.drag_freq = nf;
        self.drag_gain = ng;
        for &i in &self.selection.clone() {
            ctx.set(bp(i, bk::FREQ), (self.origin_freq[i] * ratio).clamp(20.0, 20000.0));
            if rm::uses_gain(self.bands[i].ty) {
                ctx.set(bp(i, bk::GAIN), (self.origin_gain[i] + gd).clamp(-30.0, 30.0));
            }
        }
    }

    pub fn mouse_up(&mut self, ctx: &mut dyn Ctx, ev: &mut Vec<Event>) {
        if let Some((kind, band, _, _)) = self.float_drag.take() {
            if kind == 1 || kind == 2 {
                ctx.end();
            } else {
                ctx.set_audition(false, band as i32);
            }
            return;
        }
        if self.grab_preview {
            if let Some(slot) = self.free_slot() {
                ctx.begin("Spectrum Grab");
                ctx.set(bp(slot, bk::TYPE), FilterType::Bell as i32 as f32);
                ctx.set(bp(slot, bk::FREQ), self.preview_hz);
                ctx.set(bp(slot, bk::GAIN), self.preview_db);
                ctx.set(bp(slot, bk::Q), 2.0);
                ctx.set(bp(slot, bk::SHOWN), 1.0);
                ctx.set(bp(slot, bk::ACTIVE), 1.0);
                ctx.end();
                self.select(slot, ev);
            }
            self.grab_preview = false;
            return;
        }
        if self.drag_gesture {
            ctx.end();
        }
        self.drag_gesture = false;
        self.dragging = None;
        ctx.set_audition(false, -1);
    }

    pub fn double_click(&mut self, ctx: &mut dyn Ctx, x: f32, y: f32, ev: &mut Vec<Event>) {
        if self.grab_armed {
            return;
        }
        let (x, y) = self.local(x, y);
        if self.any_split_audible() && (gfx::inside(self.legend_rect(1), x, y) || gfx::inside(self.legend_rect(2), x, y)) {
            return;
        }
        if let Some((band, kind)) = self.hit(x, y) {
            match kind {
                DragKind::Transient | DragKind::Tail => {
                    let t = kind == DragKind::Transient;
                    ctx.begin(if t { "Reset Transient Gain" } else { "Reset Tail Gain" });
                    ctx.set(bp(band, if t { bk::SPLIT_TRANS } else { bk::SPLIT_TAIL }), 0.0);
                    ctx.end();
                }
                DragKind::Center => self.open_value_entry(band, ev),
            }
            return;
        }
        let Some(slot) = self.free_slot() else { return };
        let f = x_to_frequency(x, self.w());
        let db = y_to_db(y, self.h());
        let single = self.selection.len() <= 1;
        let mut stereo = settings::default_stereo_mode();
        match settings::new_band_stereo_rule() {
            0 => stereo = settings::last_created_stereo_mode(),
            1 if single => stereo = self.bands[self.selected].stereo_mode as i32,
            _ => {}
        }
        settings::set_i32("lastCreatedStereoMode", stereo.clamp(0, 5));
        ctx.begin("Create Band");
        ctx.set(bp(slot, bk::FREQ), f);
        ctx.set(bp(slot, bk::GAIN), db);
        ctx.set(bp(slot, bk::STEREO), stereo as f32);
        ctx.set(bp(slot, bk::SHOWN), 1.0);
        ctx.set(bp(slot, bk::ACTIVE), 1.0);
        ctx.end();
        self.select(slot, ev);
    }

    pub fn open_value_entry(&mut self, band: usize, ev: &mut Vec<Event>) {
        self.value_band = Some(band);
        let b = self.bands[band];
        let pos = self.handle(band);
        ev.push(Event::TextEntry {
            band,
            rect: (self.rect.0 + pos.0 - 40.0, self.rect.1 + pos.1 - 28.0, 110.0, 22.0),
            text: format!("{} {} dB", fmt::frequency(b.frequency), fmt::gain_db(b.gain_db)),
        });
    }

    pub fn commit_value_entry(&mut self, ctx: &mut dyn Ctx, text: &str) {
        let Some(band) = self.value_band.take() else { return };
        let t = text.trim();
        if t.is_empty() {
            return;
        }
        ctx.begin("Type Value");
        for token in t.split(' ').filter(|s| !s.is_empty()) {
            if let Some(hz) = fmt::parse_frequency(token) {
                ctx.set(bp(band, bk::FREQ), hz);
            } else if let Some(db) = fmt::parse_gain_db(token) {
                ctx.set(bp(band, bk::GAIN), db);
            }
        }
        ctx.end();
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        let (x, y) = self.local(x, y);
        let hit = self.hit(x, y);
        self.hover_sat = hit.filter(|h| h.1 != DragKind::Center);
        self.cursor = Some((x, y));
        self.hover_band = hit.map(|h| h.0);
    }

    pub fn mouse_exit(&mut self) {
        self.cursor = None;
        self.hover_sat = None;
        self.hover_band = None;
    }

    pub fn wheel(&mut self, ctx: &mut dyn Ctx, x: f32, y: f32, dy: f32, mods: Modifiers) {
        let (x, y) = self.local(x, y);
        let Some((band, _)) = self.hit(x, y) else {
            if mods.alt {
                ctx.set_tilt(ctx.tilt() + dy * 3.0);
            }
            return;
        };
        if !rm::uses_q(self.bands[band].ty) {
            return;
        }
        let mut dir = if settings::reverse_wheel() { -1.0 } else { 1.0 };
        if invert_held(settings::wheel_invert_modifier(), mods) {
            dir = -dir;
        }
        ctx.begin("Edit Q");
        let next = (self.bands[band].q * 2f32.powf(dir * dy * 0.5)).clamp(0.025, 40.0);
        ctx.set(bp(band, bk::Q), next);
        ctx.end();
    }

    /// Cmd-Z, Cmd-Shift-Z / Cmd-Y, Cmd-C, Cmd-V, Cmd-D, Delete and Backspace.
    pub fn key(&mut self, ctx: &mut dyn Ctx, ch: Option<char>, delete: bool, mods: Modifiers, ev: &mut Vec<Event>) -> bool {
        if delete {
            self.remove_selected(ctx);
            return true;
        }
        if !mods.command {
            return false;
        }
        match ch {
            Some('z') if mods.shift => ctx.redo(),
            Some('z') => ctx.undo(),
            Some('y') => ctx.redo(),
            Some('c') => ctx.copy_band(self.selected),
            Some('v') => {
                if let Some(s) = ctx.paste_band(self.selected) {
                    self.select(s, ev);
                }
            }
            Some('d') => {
                if let Some(s) = ctx.duplicate_band(self.selected) {
                    self.select(s, ev);
                }
            }
            _ => return false,
        }
        true
    }

    fn remove_selected(&mut self, ctx: &mut dyn Ctx) {
        if self.selection.is_empty() {
            self.selection = vec![self.selected];
        }
        let sel = std::mem::take(&mut self.selection);
        ctx.remove_bands(&sel);
    }

    fn click_legend(&mut self, ctx: &mut dyn Ctx, x: f32, y: f32) -> bool {
        if !self.any_split_audible() {
            return false;
        }
        for which in 1..=2 {
            if !gfx::inside(self.legend_rect(which), x, y) {
                continue;
            }
            ctx.begin(if which == 1 { "Solo Transient" } else { "Solo Tonal" });
            let cur = Self::split_solo(ctx);
            ctx.set(g::SPLIT_SOLO, if cur == which { 0.0 } else { which as f32 });
            ctx.end();
            return true;
        }
        false
    }

    pub fn set_grab_armed(&mut self, armed: bool) {
        self.grab_armed = armed;
        if !armed {
            self.grab_preview = false;
        }
    }

}

/// JUCE modifier flags (Shift 1, Ctrl 2, Alt 4, Command 8) all held.
pub fn invert_held(flags: i32, m: Modifiers) -> bool {
    if flags == 0 {
        return false;
    }
    let held = (m.shift as i32) | ((m.ctrl as i32) << 1) | ((m.alt as i32) << 2) | ((m.command as i32) << 3);
    held & flags == flags
}

pub fn monitor_label(mode: i32) -> &'static str {
    ["LR", "L", "R", "M", "S"][mode.clamp(0, 4) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_numbers_never_show_negative_zero() {
        assert_eq!(format!("{:.0}", whole_number(-0.4)), "0");
        assert_eq!(format!("{:.0}", whole_number(-1.4)), "-1");
        assert_eq!(format!("{:.0}", whole_number(-0.0)), "0");
    }

    #[test]
    fn readouts_stay_inside_the_graph() {
        let mut s = Scene::new();
        let g: R = (100.0, 50.0, 400.0, 300.0);
        let inside = |r: R| r.0 >= g.0 && r.1 >= g.1 && r.0 + r.2 <= g.0 + g.2 && r.1 + r.3 <= g.1 + g.3;
        // Room on the right: the pill sits right of its anchor.
        let r = readout(&mut s, g, 200.0, 100.0, 12.0, "1.00k  +3.0 dB", 10.5, C(0xffffffff));
        assert!(inside(r) && r.0 >= 212.0, "{r:?}");
        // At the right edge it flips left of the anchor; below the bottom it is pulled back in.
        let r = readout(&mut s, g, 495.0, 345.0, 12.0, "18.0k  -6.0 dB", 10.5, C(0xffffffff));
        assert!(inside(r) && r.0 + r.2 <= 483.0, "{r:?}");
    }
}

