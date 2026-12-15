//! The analyzer behind the graph (port of Source/SpectrumAnalyzer.{h,cpp}): pre, post and sidechain
//! spectra, the two split streams, the 3D waterfall, the spectrogram and the 3D spectrogram, and the
//! resonance suppressor's reduction hanging from the top. Display settings are global and not saved.

use super::gfx::{self, Align, R};
use super::theme::{self, alpha, c, lerp, mul_alpha};
use crate::dsp::analyzer_ring::{AnalyzerRing, SIZE};
use crate::dsp::fft::{Cf, Fft};
use crate::dsp::resonance::DISPLAY_BANDS;
use crate::shared::Shared;
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Image, Point, Rect, Scene};
use std::cell::RefCell;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::Arc;

const MIN_FREQ: f32 = 20.0;
const MAX_FREQ: f32 = 20000.0;
pub const RANGE_MIN_DB: f32 = -120.0;
const MAX_DB: f32 = 0.0;
const HALF: usize = SIZE / 2;
const WATERFALL_COLUMNS: usize = 160;
const WATERFALL_DEPTH: usize = 80;
const SPECTRO_COLUMNS: usize = 512;
const SPECTRO_ROWS: usize = 240;
const TERRAIN_COLUMNS: usize = SPECTRO_COLUMNS / 2;

static RANGE_DB: AtomicU32 = AtomicU32::new(0x42b4_0000); // 90.0
static RESOLUTION: AtomicI32 = AtomicI32::new(0);
static SPEED: AtomicI32 = AtomicI32::new(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplaySettings {
    pub resolution: i32,
    pub speed: i32,
    pub range_db: f32,
}

pub fn display_settings() -> DisplaySettings {
    DisplaySettings { resolution: RESOLUTION.load(Ordering::Relaxed), speed: SPEED.load(Ordering::Relaxed), range_db: f32::from_bits(RANGE_DB.load(Ordering::Relaxed)) }
}

pub fn set_display_settings(s: DisplaySettings) {
    RANGE_DB.store(s.range_db.clamp(30.0, 120.0).to_bits(), Ordering::Relaxed);
    RESOLUTION.store(s.resolution.clamp(0, 3), Ordering::Relaxed);
    SPEED.store(s.speed.clamp(0, 2), Ordering::Relaxed);
}

fn speed_blend() -> f32 {
    [0.9, 0.5, 0.2][SPEED.load(Ordering::Relaxed).clamp(0, 2) as usize]
}

pub fn frequency_to_x(f: f32, w: f32) -> f32 {
    let (lo, hi) = (MIN_FREQ.log10(), MAX_FREQ.log10());
    w * (f.clamp(MIN_FREQ, MAX_FREQ).log10() - lo) / (hi - lo)
}

pub fn db_to_y(db: f32, h: f32) -> f32 {
    let bottom = -display_settings().range_db;
    let c = db.clamp(bottom, MAX_DB);
    h * (1.0 - (c - bottom) / (MAX_DB - bottom))
}

pub fn apply_display_tilt(db: f32, f: f32, db_per_oct: f32, pivot: f32) -> f32 {
    db + db_per_oct * (f.max(1.0) / pivot.max(1.0)).log2()
}

fn gain_to_db(g: f32, floor: f32) -> f32 {
    if g > 0.0 {
        (20.0 * g.log10()).max(floor)
    } else {
        floor
    }
}

#[derive(Clone)]
struct Cache {
    valid: bool,
    gen_l: u32,
    gen_r: u32,
    monitor: i32,
    mags: Vec<f32>,
}

impl Default for Cache {
    fn default() -> Self {
        Self { valid: false, gen_l: 0, gen_r: 0, monitor: 0, mags: vec![RANGE_MIN_DB; HALF] }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PathGeomKey {
    resolution: i32,
    sr_bits: u64,
    tilt_bits: u32,
    centre_bits: u32,
    range_bits: u32,
    r_bits: (u32, u32, u32, u32),
}

#[derive(Clone, Copy)]
struct PathGeomPoint {
    bin: u16,
    x: f32,
    tilt: f32,
}

struct PathGeom {
    key: PathGeomKey,
    points: Vec<PathGeomPoint>,
}

#[derive(Default)]
struct SpectroCache {
    img: Option<Arc<Image>>,
    buf: Vec<u32>,
    row: Vec<u32>,
    cols: Vec<u16>,
    pw: usize,
    ph: usize,
    x0: i64,
    y0: i64,
    scale_bits: u32,
    version: u64,
    count: usize,
}

pub struct Analyzer {
    fft: Fft,
    window: Vec<f32>,
    buf: Vec<Cf>,
    scratch_l: Box<[f32; SIZE]>,
    scratch_r: Box<[f32; SIZE]>,
    pub pre: Vec<f32>,
    pub post: Vec<f32>,
    pub side: Vec<f32>,
    pub trans: Vec<f32>,
    pub tonal: Vec<f32>,
    cache: [Cache; 5],
    pub frozen: bool,
    pub monitor_mode: i32,
    waterfall: Vec<[f32; WATERFALL_COLUMNS]>,
    waterfall_write: usize,
    waterfall_count: usize,
    /// Spectrogram rows, newest first, as level 0..1 per column.
    spectro: Vec<[f32; SPECTRO_COLUMNS]>,
    spectro_count: usize,
    terrain: Vec<f32>,
    terrain_write: usize,
    terrain_tick: i64,
    spectro_version: u64,
    spectro_cache: SpectroCache,
    path_geom: RefCell<Option<PathGeom>>,
}

impl Default for Analyzer {
    fn default() -> Self {
        let n = SIZE as f32;
        let raw: Vec<f32> = (0..SIZE).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (n - 1.0)).cos()).collect();
        let sum: f32 = raw.iter().sum();
        let window = raw.iter().map(|w| w * n / sum).collect();
        Self {
            fft: Fft::new(crate::dsp::analyzer_ring::ORDER),
            window,
            buf: vec![Cf::default(); SIZE],
            scratch_l: Box::new([0.0; SIZE]),
            scratch_r: Box::new([0.0; SIZE]),
            pre: vec![RANGE_MIN_DB; HALF],
            post: vec![RANGE_MIN_DB; HALF],
            side: vec![RANGE_MIN_DB; HALF],
            trans: vec![0.0; HALF],
            tonal: vec![0.0; HALF],
            cache: Default::default(),
            frozen: false,
            monitor_mode: 0,
            waterfall: vec![[0.0; WATERFALL_COLUMNS]; WATERFALL_DEPTH],
            waterfall_write: 0,
            waterfall_count: 0,
            spectro: vec![[0.0; SPECTRO_COLUMNS]; SPECTRO_ROWS],
            spectro_count: 0,
            terrain: vec![0.0; TERRAIN_COLUMNS * SPECTRO_ROWS],
            terrain_write: 0,
            terrain_tick: 0,
            spectro_version: 0,
            spectro_cache: SpectroCache::default(),
            path_geom: RefCell::new(None),
        }
    }
}

impl Analyzer {
    fn transform(&mut self, time: &[f32; SIZE], out: &mut [f32]) {
        for (i, v) in self.buf.iter_mut().enumerate() {
            *v = Cf::new(time[i] * self.window[i], 0.0);
        }
        self.fft.forward(&mut self.buf);
        for (i, o) in out.iter_mut().enumerate().take(HALF) {
            *o = self.buf[i].norm() / SIZE as f32;
        }
    }

    fn compute(&mut self, l: &AnalyzerRing, r: &AnalyzerRing, which: usize, out: &mut [f32]) {
        let (gl, gr) = (l.generation(), r.generation());
        let cc = &self.cache[which];
        if cc.valid && cc.gen_l == gl && cc.gen_r == gr && cc.monitor == self.monitor_mode {
            out.copy_from_slice(&cc.mags);
            return;
        }
        let mode = self.monitor_mode;
        let mut sl = std::mem::replace(&mut self.scratch_l, Box::new([0.0; SIZE]));
        let mut sr = std::mem::replace(&mut self.scratch_r, Box::new([0.0; SIZE]));
        match mode {
            1 => {
                l.copy_latest(&mut sl);
                sr.copy_from_slice(&sl[..]);
            }
            2 => {
                r.copy_latest(&mut sl);
                sr.copy_from_slice(&sl[..]);
            }
            3 | 4 => {
                l.copy_latest(&mut sl);
                r.copy_latest(&mut sr);
                for i in 0..SIZE {
                    let m = 0.5 * (sl[i] + sr[i]);
                    let s = 0.5 * (sl[i] - sr[i]);
                    sl[i] = if mode == 3 { m } else { s };
                }
            }
            _ => {
                l.copy_latest(&mut sl);
                r.copy_latest(&mut sr);
            }
        }
        let mut left = vec![0.0f32; HALF];
        self.transform(&sl, &mut left);
        if mode == 0 {
            let mut right = vec![0.0f32; HALF];
            self.transform(&sr, &mut right);
            for i in 0..HALF {
                out[i] = gain_to_db((0.5 * (left[i] * left[i] + right[i] * right[i])).sqrt(), RANGE_MIN_DB);
            }
        } else {
            for i in 0..HALF {
                out[i] = gain_to_db(left[i], RANGE_MIN_DB);
            }
        }
        self.scratch_l = sl;
        self.scratch_r = sr;
        let cc = &mut self.cache[which];
        cc.valid = true;
        cc.gen_l = gl;
        cc.gen_r = gr;
        cc.monitor = mode;
        cc.mags.copy_from_slice(out);
    }

    /// One timer tick. Returns whether the picture moved.
    pub fn tick(&mut self, sh: &Shared, source: i32, sample_rate: f32, tilt: f32, centre: f32) -> bool {
        if self.frozen {
            return false;
        }
        let amount = speed_blend();
        let mut fresh = vec![0.0f32; HALF];
        let blend = |shown: &mut Vec<f32>, fresh: &[f32]| {
            let mut moved = false;
            for (s, f) in shown.iter_mut().zip(fresh) {
                let n = *s + amount * (f - *s);
                moved |= n.to_bits() != s.to_bits();
                *s = n;
            }
            moved
        };
        let mut moved = false;
        self.compute(&sh.pre_l, &sh.pre_r, 0, &mut fresh);
        moved |= blend(&mut self.pre, &fresh);
        self.compute(&sh.post_l, &sh.post_r, 1, &mut fresh);
        moved |= blend(&mut self.post, &fresh);
        self.compute(&sh.side_l, &sh.side_r, 2, &mut fresh);
        moved |= blend(&mut self.side, &fresh);
        if sh.split_spectrum_active.load(Ordering::Relaxed) {
            self.compute(&sh.split_trans_l, &sh.split_trans_r, 3, &mut fresh);
            moved |= blend(&mut self.trans, &fresh);
            self.compute(&sh.split_tonal_l, &sh.split_tonal_r, 4, &mut fresh);
            moved |= blend(&mut self.tonal, &fresh);
        }
        let sr = if sample_rate > 0.0 { sample_rate } else { 44100.0 };
        let bin_hz = sr / SIZE as f32;
        let at = |mags: &[f32], f: f32| {
            let bin = f / bin_hz;
            let i0 = (bin.floor() as i32).clamp(1, HALF as i32 - 2) as usize;
            let frac = (bin - i0 as f32).clamp(0.0, 1.0);
            (1.0 - frac) * mags[i0] + frac * mags[i0 + 1]
        };
        if source == 3 {
            let mut slice = [0.0f32; WATERFALL_COLUMNS];
            for (col, v) in slice.iter_mut().enumerate() {
                let f = 20.0 * 1000f32.powf(col as f32 / (WATERFALL_COLUMNS - 1) as f32);
                let bin = f / bin_hz;
                let i0 = (bin.floor() as i32).clamp(1, HALF as i32 - 2) as usize;
                let frac = bin - i0 as f32;
                let raw = (1.0 - frac) * self.post[i0] + frac * self.post[i0 + 1];
                *v = apply_display_tilt(raw, f, tilt, centre);
            }
            self.waterfall[self.waterfall_write] = slice;
            self.waterfall_write = (self.waterfall_write + 1) % WATERFALL_DEPTH;
            self.waterfall_count = (self.waterfall_count + 1).min(WATERFALL_DEPTH);
        }
        if source >= 4 {
            let floor = -display_settings().range_db;
            let mut row = [0.0f32; SPECTRO_COLUMNS];
            for (col, v) in row.iter_mut().enumerate() {
                let f = 20.0 * 1000f32.powf(col as f32 / (SPECTRO_COLUMNS - 1) as f32);
                let db = apply_display_tilt(at(&self.post, f), f, tilt, centre);
                *v = ((db - floor) / (MAX_DB - floor)).clamp(0.0, 1.0);
                if col & 1 == 0 {
                    self.terrain[self.terrain_write * TERRAIN_COLUMNS + col / 2] = *v;
                }
            }
            self.spectro.rotate_right(1);
            self.spectro[0] = row;
            self.terrain_write = (self.terrain_write + 1) % SPECTRO_ROWS;
            self.terrain_tick += 1;
            self.spectro_count = (self.spectro_count + 1).min(SPECTRO_ROWS);
            self.spectro_version = self.spectro_version.wrapping_add(1);
        }
        // A scrolling waterfall or spectrogram changes every tick. A line plot changes only
        // when a displayed bin's bits change, so a settled trace does not ask for a repaint.
        if source >= 3 { true } else { moved }
    }

    /// Frequency of the held local maximum closest to `hz`, or `hz` when the trace is quiet.
    pub fn peak_near(&self, hz: f32, sample_rate: f32) -> f32 {
        let sr = if sample_rate > 0.0 { sample_rate as f64 } else { 44100.0 };
        let target = hz.clamp(MIN_FREQ, MAX_FREQ).ln();
        let mut best = None;
        let mut best_d = 1000.0f32;
        for i in 2..HALF - 1 {
            let f = (i as f64 * sr / SIZE as f64) as f32;
            if !(MIN_FREQ..=MAX_FREQ).contains(&f) {
                continue;
            }
            let db = self.post[i];
            if db < -80.0 || db < self.post[i - 1] || db < self.post[i + 1] {
                continue;
            }
            let d = (f.ln() - target).abs();
            if d < best_d {
                best_d = d;
                best = Some(i);
            }
        }
        match best {
            Some(i) => (i as f64 * sr / SIZE as f64) as f32,
            None => hz.clamp(MIN_FREQ, MAX_FREQ),
        }
    }

    pub fn dominant_peak(&self, sample_rate: f32) -> (f32, f32) {
        let sr = if sample_rate > 0.0 { sample_rate as f64 } else { 44100.0 };
        let (mut hz, mut db) = (0.0f32, RANGE_MIN_DB);
        for i in 1..HALF {
            let f = (i as f64 * sr / SIZE as f64) as f32;
            if (MIN_FREQ..=MAX_FREQ).contains(&f) && self.post[i] > db {
                db = self.post[i];
                hz = f;
            }
        }
        (hz, db)
    }

    fn path(&self, mags: &[f32], r: R, sample_rate: f32, tilt: f32, centre: f32) -> Vec<Point> {
        let sr = if sample_rate > 0.0 { sample_rate as f64 } else { 44100.0 };
        let resolution = RESOLUTION.load(Ordering::Relaxed);
        let stride = 1usize << resolution;
        let range = display_settings().range_db;
        let key = PathGeomKey {
            resolution,
            sr_bits: sr.to_bits(),
            tilt_bits: tilt.to_bits(),
            centre_bits: centre.to_bits(),
            range_bits: range.to_bits(),
            r_bits: (r.0.to_bits(), r.1.to_bits(), r.2.to_bits(), r.3.to_bits()),
        };
        let mut cache = self.path_geom.borrow_mut();
        if cache.as_ref().is_none_or(|g| g.key != key) {
            let (lo, hi) = (MIN_FREQ.log10(), MAX_FREQ.log10());
            let pivot = centre.max(1.0);
            let mut points = Vec::new();
            let mut i = 1;
            while i < HALF {
                let f = ((i as f64 + 0.5 * (stride - 1) as f64) * sr / SIZE as f64) as f32;
                if (MIN_FREQ..=MAX_FREQ).contains(&f) {
                    let x = r.0 + r.2 * (f.clamp(MIN_FREQ, MAX_FREQ).log10() - lo) / (hi - lo);
                    let tilt_term = tilt * (f.max(1.0) / pivot).log2();
                    points.push(PathGeomPoint { bin: i as u16, x, tilt: tilt_term });
                }
                i += stride;
            }
            *cache = Some(PathGeom { key, points });
        }
        let geom = cache.as_ref().unwrap();
        let bottom = -range;
        let mut pts = Vec::with_capacity(geom.points.len());
        for gp in &geom.points {
            let i = gp.bin as usize;
            let mut peak = mags[i];
            for k in 1..stride {
                if i + k < HALF {
                    peak = peak.max(mags[i + k]);
                }
            }
            let shown = peak + gp.tilt;
            let c = shown.clamp(bottom, MAX_DB);
            let y = r.1 + r.3 * (1.0 - (c - bottom) / (MAX_DB - bottom));
            pts.push(Point::new(gp.x, y));
        }
        pts
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, s: &mut Scene, r: R, sh: &Shared, source: i32, sample_rate: f32, tilt: f32, centre: f32) {
        let p = theme::get();
        match source {
            3 => return self.paint_waterfall(s, r),
            4 => return self.paint_spectrogram(s, r),
            5 => return self.paint_spectrogram_3d(s, r),
            _ => {}
        }
        let main = match source {
            1 => &self.pre,
            2 => &self.side,
            _ => &self.post,
        };
        let main_path = self.path(main, r, sample_rate, tilt, centre);
        let bottom = r.1 + r.3;
        let two = source == 0 && sh.split_spectrum_active.load(Ordering::Relaxed);
        if two {
            for (mags, col) in [(&self.tonal, p.split_tonal), (&self.trans, p.split_trans)] {
                let path = self.path(mags, r, sample_rate, tilt, centre);
                if !gfx::curve_fill_strokes(s, &path, bottom, alpha(col, 0.34), alpha(col, 0.02), &[(alpha(col, 0.16), 5.0), (alpha(col, 0.85), 1.5)]) {
                    gfx::fill_under(s, &path, bottom, alpha(col, 0.34), alpha(col, 0.02));
                    gfx::polyline(s, &path, alpha(col, 0.16), 5.0);
                    gfx::polyline(s, &path, alpha(col, 0.85), 1.5);
                }
            }
        } else if !gfx::curve_fill_strokes(s, &main_path, bottom, alpha(c(0xff35c6f0), 0.30), alpha(c(0xff35c6f0), 0.015), &[(alpha(c(0xff35c6f0), 0.14), 6.0), (p.post_spectrum, 1.8)]) {
            gfx::fill_under(s, &main_path, bottom, alpha(c(0xff35c6f0), 0.30), alpha(c(0xff35c6f0), 0.015));
            gfx::polyline(s, &main_path, alpha(c(0xff35c6f0), 0.14), 6.0);
            gfx::polyline(s, &main_path, p.post_spectrum, 1.8);
        }
        if source == 0 {
            let pre = self.path(&self.pre, r, sample_rate, tilt, centre);
            gfx::polyline(s, &pre, p.pre_spectrum, 1.0);
        }
        // Tags stack down the left, under the graph's frequency labels and right of its dB labels.
        let ink = alpha(p.scope_ink, 0.85);
        let mut tags: Vec<String> = Vec::new();
        if source != 0 {
            tags.push(if source == 1 { "PRE" } else { "SIDECHAIN" }.into());
        }
        if tilt.abs() > 0.05 {
            tags.push(format!("TILT {:.1}", tilt));
        }
        if self.frozen {
            tags.push("FROZEN".into());
        }
        let (tag_x, tag_y) = (r.0 + 34.0, r.1 + 22.0);
        for (k, t) in tags.iter().enumerate() {
            gfx::text(s, (tag_x, tag_y + 16.0 * k as f32, 120.0, 14.0), t, 11.0, ink, Align::Left);
        }
        if self.frozen {
            let (hz, db) = self.dominant_peak(sample_rate);
            if hz > 0.0 {
                let x = r.0 + frequency_to_x(hz, r.2);
                let y = r.1 + db_to_y(db, r.3);
                gfx::line(s, x, y - 8.0, x, y + 8.0, ink, 1.0);
                gfx::line(s, x - 8.0, y, x + 8.0, y, ink, 1.0);
                super::graph::readout(s, r, x, y - 24.0, 6.0, &format!("{:.0} Hz", hz), 10.5, p.text_bright);
            }
        }
        if sh.spectral_active.load(Ordering::Relaxed) {
            let top = r.1;
            let px_per_db = r.3 * 0.018;
            let mut cut = Vec::with_capacity(DISPLAY_BANDS);
            let mut deepest = 0.0f32;
            for b in 0..DISPLAY_BANDS {
                let db = sh.reduction.get(b);
                deepest = deepest.max(db);
                cut.push(Point::new(r.0 + r.2 * b as f32 / (DISPLAY_BANDS - 1) as f32, top + db.min(24.0) * px_per_db));
            }
            let col = c(0xffb58cff);
            if !gfx::curve_fill_strokes(s, &cut, top, alpha(col, 0.10), alpha(col, 0.55), &[(alpha(col, 0.9), 1.2)]) {
                gfx::fill_under(s, &cut, top, alpha(col, 0.10), alpha(col, 0.55));
                // Only the hanging edge: the top of the curtain is the top of the plot.
                gfx::polyline(s, &cut, alpha(col, 0.9), 1.2);
            }
            if deepest > 0.2 {
                super::graph::readout(s, r, tag_x, tag_y + 16.0 * tags.len() as f32, 0.0, &format!("-{:.1} dB", deepest), 9.5, theme::accent_text(col, 0.2));
            }
        }
    }

    fn waiting(s: &mut Scene, r: R) {
        // The 3D and spectrogram wells are dark in every theme, so Light keeps a light grey here.
        let p = theme::get();
        gfx::text(s, r, "Waiting for audio...", 12.0, if p.light { c(0xff8a949b) } else { p.text_dim }, Align::Centre);
    }

    fn paint_waterfall(&self, s: &mut Scene, r: R) {
        let p = theme::get();
        if self.waterfall_count == 0 {
            return Self::waiting(s, r);
        }
        let sc = super::path_raster::current_scale();
        if !(sc > 0.0) {
            return;
        }
        let floor = -display_settings().range_db;
        let front_base = r.1 + r.3 - r.3 * 0.30;
        let back_base = r.1 + r.3 * 0.20;
        let front_h = r.3 * 0.30;
        let geometry = |t: f32| {
            let depth = 1.0 - (1.0 - t) * (1.0 - t);
            let scale = 1.0 - (1.0 - 0.74) * depth;
            let width = r.2 * scale;
            (r.0 + r.2 * 0.5 - width * 0.5, width, front_base + (back_base - front_base) * depth, front_h * scale)
        };
        let age_t = |age: usize| age as f32 / (WATERFALL_DEPTH - 1) as f32;
        let green = c(0xff34e0a1);
        let blue = c(0xff1e4fd8);
        let mut layers: Vec<RidgeLayer> = Vec::with_capacity(self.waterfall_count);
        let mut newest: Vec<Point> = Vec::new();
        for age in 0..self.waterfall_count {
            let idx = (self.waterfall_write + 2 * WATERFALL_DEPTH - 1 - age) % WATERFALL_DEPTH;
            let sl = &self.waterfall[idx];
            let (left, width, base, height) = geometry(age_t(age));
            let mut pts = Vec::with_capacity(WATERFALL_COLUMNS);
            let mut logical = if age == 0 { Vec::with_capacity(WATERFALL_COLUMNS) } else { Vec::new() };
            let mut ymin = f32::MAX;
            for (i, m) in sl.iter().enumerate() {
                let x = left + width * i as f32 / (WATERFALL_COLUMNS - 1) as f32;
                let norm = ((m - floor) / (MAX_DB - floor)).clamp(0.0, 1.0);
                let y = base - height * norm;
                ymin = ymin.min(y);
                pts.push(Point::new(x * sc, y * sc));
                if age == 0 {
                    logical.push(Point::new(x, y));
                }
            }
            let fade = 1.0 - 0.80 * age_t(age);
            let a = if age == 0 { 0.42 } else { 0.20 } * fade;
            let lut = ridge_lut(alpha(green, a), alpha(blue, a * 0.55));
            layers.push(RidgeLayer { pts, base: base * sc, ymin: ymin * sc, lut });
            if age == 0 {
                newest = logical;
            }
        }
        render_ridges(s, r, &layers, sc);
        let seconds = WATERFALL_DEPTH as f32 / 30.0;
        let mut sec = 0.5;
        while sec < seconds {
            let (l, w, b, _) = geometry(sec / seconds);
            let whole = (sec - sec.round()).abs() < 0.01;
            gfx::line(s, l, b, l + w, b, alpha(c(0xffffffff), if whole { 0.10 } else { 0.05 }), 1.0);
            if whole {
                gfx::text(s, (l + w + 4.0, b - 6.0, 30.0, 12.0), &format!("-{} s", sec.round() as i32), 9.0, c(0xff8a949b), Align::Left);
            }
            sec += 0.5;
        }
        if !newest.is_empty() {
            gfx::polyline(s, &newest, alpha(green, 0.30), 4.5);
            gfx::polyline(s, &newest, green, 1.8);
        }
        gfx::line(s, r.0, front_base, r.0 + r.2, front_base, alpha(c(0xffffffff), 0.22), 1.0);
        gfx::text(s, (r.0 + r.2 - 40.0, front_base + 3.0, 34.0, 12.0), "now", 9.0, c(0xff8a949b), Align::Right);
        let rng = display_settings().range_db;
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;
        for k in 0..=3 {
            let db = -(rng / 3.0) * k as f32;
            let y = front_base - front_h * ((db - floor) / (MAX_DB - floor));
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        let plate = (r.0 + r.2 - 48.0, min_y - 6.0, 44.0, (max_y - min_y) + 12.0);
        gfx::fill_round(s, plate, 4.0, p.graph_background);
        for k in 0..=3 {
            let db = -(rng / 3.0) * k as f32;
            let y = front_base - front_h * ((db - floor) / (MAX_DB - floor));
            gfx::text(s, (r.0 + r.2 - 44.0, y - 6.0, 40.0, 12.0), &format!("{} dB", db.round() as i32), 9.0, c(0xff8a949b), Align::Right);
        }
    }

    fn paint_spectrogram(&mut self, s: &mut Scene, r: R) {
        if self.spectro_count == 0 {
            return Self::waiting(s, r);
        }
        let sc = super::path_raster::current_scale();
        if !(sc > 0.0) {
            return;
        }
        let x0 = (r.0 * sc).round() as i64;
        let y0 = (r.1 * sc).round() as i64;
        let x1 = ((r.0 + r.2) * sc).round() as i64;
        let y1 = ((r.1 + r.3) * sc).round() as i64;
        let (pw, ph) = ((x1 - x0).max(0) as usize, (y1 - y0).max(0) as usize);
        if pw == 0 || ph == 0 {
            return;
        }
        let img = self.spectro_cache.sync(&self.spectro, self.spectro_count, self.spectro_version, pw, ph, x0, y0, sc);
        if let Some(img) = img {
            s.image(&img, Rect::new(x0 as f32 / sc, y0 as f32 / sc, pw as f32 / sc, ph as f32 / sc), 1.0);
        }
        let seconds = SPECTRO_ROWS as f32 / 30.0;
        let mut sec = 1.0;
        while sec < seconds {
            let y = r.1 + r.3 * sec / seconds;
            gfx::hline(s, y, r.0, r.0 + r.2, alpha(c(0xffffffff), 0.07));
            gfx::text(s, (r.0 + r.2 - 40.0, y - 12.0, 34.0, 11.0), &format!("-{} s", sec as i32), 9.0, c(0xff8a949b), Align::Right);
            sec += 1.0;
        }
    }

    fn paint_spectrogram_3d(&self, s: &mut Scene, r: R) {
        if self.spectro_count == 0 {
            return Self::waiting(s, r);
        }
        let sc = super::path_raster::current_scale();
        if !(sc > 0.0) {
            return;
        }
        let front_base = r.1 + r.3 - r.3 * 0.30;
        let back_base = r.1 + r.3 * 0.26;
        let front_h = r.3 * 0.34;
        let geometry = |t: f32| {
            let depth = 1.0 - (1.0 - t) * (1.0 - t);
            let scale = 1.0 - (1.0 - 0.46) * depth;
            let width = r.2 * scale;
            (r.0 + r.2 * 0.5 - width * 0.5, width, front_base + (back_base - front_base) * depth, front_h * scale)
        };
        let mut layers: Vec<RidgeLayer> = Vec::with_capacity(self.spectro_count / 2 + 1);
        let mut newest: Vec<Point> = Vec::new();
        for age in 0..self.spectro_count {
            if age != 0 && ((self.terrain_tick - 1 - age as i64) & 1) != 0 {
                continue;
            }
            let ring = ((self.terrain_write as i64 - 1 - age as i64).rem_euclid(SPECTRO_ROWS as i64)) as usize;
            let levels = &self.terrain[ring * TERRAIN_COLUMNS..(ring + 1) * TERRAIN_COLUMNS];
            let t = age as f32 / SPECTRO_ROWS as f32;
            let (left, width, base, height) = geometry(t);
            let shade = 1.0 - 0.55 * t;
            let mut pts = Vec::with_capacity(TERRAIN_COLUMNS);
            let mut logical = if age == 0 { Vec::with_capacity(TERRAIN_COLUMNS) } else { Vec::new() };
            let mut peak = 0.0f32;
            let mut ymin = f32::MAX;
            for (ci, lv) in levels.iter().enumerate() {
                peak = peak.max(*lv);
                let x = left + width * ci as f32 / (TERRAIN_COLUMNS - 1) as f32;
                let y = base - height * lv;
                ymin = ymin.min(y);
                pts.push(Point::new(x * sc, y * sc));
                if age == 0 {
                    logical.push(Point::new(x, y));
                }
            }
            let top = darken(spectrogram_colour(peak.max(0.4)), shade);
            let bottom = alpha(darken(spectrogram_colour(0.18), shade), 0.35);
            let lut = ridge_lut(top, bottom);
            layers.push(RidgeLayer { pts, base: base * sc, ymin: ymin * sc, lut });
            if age == 0 {
                newest = logical;
            }
        }
        render_ridges(s, r, &layers, sc);
        let seconds = SPECTRO_ROWS as f32 / 30.0;
        let mut sec = 1.0;
        while sec < seconds {
            let (l, w, b, _) = geometry(sec / seconds);
            let labelled = (sec as i32) % 2 == 0;
            gfx::line(s, l, b, l + w, b, alpha(c(0xffffffff), if labelled { 0.10 } else { 0.05 }), 1.0);
            if labelled {
                gfx::text(s, (l + w + 4.0, b - 6.0, 30.0, 12.0), &format!("-{} s", sec as i32), 9.0, c(0xff8a949b), Align::Left);
            }
            sec += 1.0;
        }
        if !newest.is_empty() {
            gfx::polyline(s, &newest, alpha(spectrogram_colour(0.8), 0.5), 4.0);
            gfx::polyline(s, &newest, alpha(c(0xffffffff), 0.9), 1.4);
        }
        gfx::line(s, r.0, front_base, r.0 + r.2, front_base, alpha(c(0xffffffff), 0.22), 1.0);
        gfx::text(s, (r.0 + r.2 - 40.0, front_base + 3.0, 34.0, 12.0), "now", 9.0, c(0xff8a949b), Align::Right);
    }
}

struct RidgeLayer {
    pts: Vec<Point>,
    base: f32,
    ymin: f32,
    lut: [u32; 256],
}

fn over_bg(bg: C, col: C) -> u32 {
    let a = col.alpha_f();
    let ch = |s: u8, d: u8| (d as f32 * (1.0 - a) + s as f32 * a).round() as u32;
    0xff00_0000 | (ch(col.r(), bg.r()) << 16) | (ch(col.g(), bg.g()) << 8) | ch(col.b(), bg.b())
}

fn ridge_lut(top: C, bottom: C) -> [u32; 256] {
    let mut lut = [0u32; 256];
    for (i, e) in lut.iter_mut().enumerate() {
        let col = top.mix(bottom, i as f32 / 255.0);
        let a = col.alpha_f();
        let pa = (a * 255.0).round() as u32;
        let ch = |v: u8| (v as f32 * a).round() as u32;
        *e = (pa << 24) | (ch(col.r()) << 16) | (ch(col.g()) << 8) | ch(col.b());
    }
    lut
}

fn scale_premul(p: u32, cov: f32) -> u32 {
    let ch = |sh: u32| (((p >> sh) & 255) as f32 * cov).round().min(255.0) as u32;
    (ch(24) << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

fn add_covered(v: &mut Vec<(i64, i64)>, a: i64, b: i64) {
    if b <= a {
        return;
    }
    let mut i = 0;
    while i < v.len() && v[i].1 < a {
        i += 1;
    }
    let mut j = i;
    let (mut na, mut nb) = (a, b);
    while j < v.len() && v[j].0 <= nb {
        na = na.min(v[j].0);
        nb = nb.max(v[j].1);
        j += 1;
    }
    if j > i {
        v.drain(i..j);
    }
    v.insert(i, (na, nb));
}

#[allow(clippy::too_many_lines)]
fn render_ridges(s: &mut Scene, r: R, layers: &[RidgeLayer], scale: f32) {
    if layers.is_empty() {
        return;
    }
    let x0 = (r.0 * scale).round() as i64;
    let x1 = ((r.0 + r.2) * scale).round() as i64;
    let plot_top = (r.1 * scale).round() as i64;
    let plot_bot = ((r.1 + r.3) * scale).round() as i64;
    let mut top = plot_bot;
    let mut bottom = plot_top;
    for l in layers {
        top = top.min(l.ymin.floor() as i64);
        bottom = bottom.max(l.base.ceil() as i64);
    }
    top = top.max(plot_top);
    bottom = bottom.min(plot_bot);
    let w = (x1 - x0).max(0) as usize;
    let h = (bottom - top).max(0) as usize;
    if w == 0 || h == 0 {
        return;
    }
    let mut arc = gfx::zeroed_pixel_arc(w * h);
    let px = std::sync::Arc::get_mut(&mut arc).expect("unique");
    let geoms: Vec<(i64, i64)> = layers
        .iter()
        .map(|l| {
            let width = (l.pts[l.pts.len() - 1].x - l.pts[0].x).max(1e-3);
            let inv_d = 1.0 / (width + (l.base - l.ymin).max(0.0) + 1e-3);
            let scale_s = inv_d * 255.0;
            ((scale_s * 65536.0) as i64, (-(l.pts[0].x + l.ymin) * scale_s * 65536.0 + 32768.0) as i64)
        })
        .collect();
    let mut covered: Vec<(i64, i64)> = Vec::new();
    for xi in 0..w {
        let xabs = x0 + xi as i64;
        let xc = xabs as f32 + 0.5;
        covered.clear();
        for (li, l) in layers.iter().enumerate() {
            let n = l.pts.len();
            if n < 2 {
                continue;
            }
            let lx0 = l.pts[0].x;
            let lx1 = l.pts[n - 1].x;
            if xc < lx0 - 0.5 || xc > lx1 + 0.5 {
                break;
            }
            let u = ((xc - lx0) / (lx1 - lx0).max(1e-6)).clamp(0.0, 1.0);
            let f = u * (n - 1) as f32;
            let i0 = (f.floor() as usize).min(n - 2);
            let ft = f - i0 as f32;
            let yc = l.pts[i0].y + (l.pts[i0 + 1].y - l.pts[i0].y) * ft;
            let lo = yc.min(l.base);
            let hi = yc.max(l.base);
            let r0 = (lo.floor() as i64).max(top);
            let r1 = (hi.ceil() as i64).min(bottom);
            if r1 <= r0 {
                continue;
            }
            let (sq, cq) = geoms[li];
            let mut cur = r0;
            for &(ca, cb) in &covered {
                if cb <= cur {
                    continue;
                }
                if ca >= r1 {
                    break;
                }
                if ca > cur {
                    paint_ridge_rows(px, w, top, xi, cur, ca.min(r1), lo, hi, xabs, sq, cq, l);
                }
                cur = cur.max(cb);
                if cur >= r1 {
                    break;
                }
            }
            if cur < r1 {
                paint_ridge_rows(px, w, top, xi, cur, r1, lo, hi, xabs, sq, cq, l);
            }
            add_covered(&mut covered, r0, r1);
        }
    }
    gfx::clip_image_corners(px, w, h, x0, top);
    gfx::emit_image_tiles(s, &arc, w, h, x0, top, scale);
}

#[allow(clippy::too_many_arguments)]
fn paint_ridge_rows(px: &mut [u32], w: usize, top: i64, xi: usize, a: i64, b: i64, lo: f32, hi: f32, xabs: i64, sq: i64, cq: i64, l: &RidgeLayer) {
    let mut q = (xabs + a + 1) * sq + cq;
    for ar in a..b {
        let qrow = q;
        q += sq;
        let col = l.lut[((qrow >> 16).clamp(0, 255)) as usize];
        let p = if ar == a || ar == b - 1 {
            let cov = (hi.min((ar + 1) as f32) - lo.max(ar as f32)).clamp(0.0, 1.0);
            if cov >= 0.999 { col } else { scale_premul(col, cov) }
        } else {
            col
        };
        px[(ar - top) as usize * w + xi] = p;
    }
}

impl SpectroCache {
    #[allow(clippy::too_many_arguments)]
    fn sync(&mut self, spectro: &[[f32; SPECTRO_COLUMNS]], count: usize, version: u64, pw: usize, ph: usize, x0: i64, y0: i64, scale: f32) -> Option<Arc<Image>> {
        let bg = theme::get().graph_background;
        let bg_u32 = over_bg(bg, bg);
        let geom = self.pw == pw && self.ph == ph && self.x0 == x0 && self.y0 == y0 && self.scale_bits == scale.to_bits();
        if geom && self.version == version && self.img.is_some() {
            return self.img.clone();
        }
        if !geom {
            self.cols.clear();
            self.cols.reserve(pw);
            for x in 0..pw {
                let col = (((x as f32 + 0.5) / pw as f32 * SPECTRO_COLUMNS as f32).floor() as usize).min(SPECTRO_COLUMNS - 1);
                self.cols.push(col as u16);
            }
            self.buf.clear();
            self.buf.resize(pw * ph, bg_u32);
            self.row.resize(pw, bg_u32);
            self.pw = pw;
            self.ph = ph;
            self.x0 = x0;
            self.y0 = y0;
            self.scale_bits = scale.to_bits();
            self.count = 0;
            self.version = version.wrapping_sub(1);
        }
        let band = |age: usize| {
            let start = (age * ph).div_ceil(SPECTRO_ROWS);
            let end = ((age + 1) * ph).div_ceil(SPECTRO_ROWS);
            (start.min(ph), end.min(ph))
        };
        let new_count = count.min(SPECTRO_ROWS);
        let full = self.count == 0 || version != self.version.wrapping_add(1) || new_count < self.count;
        let fill_row = |row: &[f32; SPECTRO_COLUMNS], cols: &[u16], out: &mut [u32]| {
            let mut pal = [bg_u32; 25];
            for (q, p) in pal.iter_mut().enumerate() {
                let v = q as f32 / 24.0;
                let col = mul_alpha(spectrogram_colour(v), 0.88);
                if col.a() > 3 {
                    *p = over_bg(bg, col);
                }
            }
            for (x, o) in out.iter_mut().enumerate() {
                let q = ((row[cols[x] as usize] * 24.0) as i32).clamp(0, 24) as usize;
                *o = pal[q];
            }
        };
        if full {
            self.buf.fill(bg_u32);
            for age in 0..new_count {
                fill_row(&spectro[age], &self.cols, &mut self.row);
                let (a, b) = band(age);
                for y in a..b {
                    self.buf[y * pw..(y + 1) * pw].copy_from_slice(&self.row);
                }
            }
            self.count = new_count;
        } else {
            let old_count = self.count;
            let mut row = std::mem::take(&mut self.row);
            fill_row(&spectro[0], &self.cols, &mut row);
            for age in (1..new_count).rev() {
                let src_age = age - 1;
                if src_age >= old_count {
                    continue;
                }
                let (sa, _) = band(src_age);
                let (ta, tb) = band(age);
                if ta >= tb {
                    continue;
                }
                let src_row = sa.min(ph - 1);
                let split = ta * pw;
                let (upper, lower) = self.buf.split_at_mut(split);
                let src = &upper[src_row * pw..src_row * pw + pw];
                for y in ta..tb {
                    lower[(y - ta) * pw..(y - ta + 1) * pw].copy_from_slice(src);
                }
            }
            let (ta, tb) = band(0);
            for y in ta..tb {
                self.buf[y * pw..(y + 1) * pw].copy_from_slice(&row);
            }
            self.row = row;
            self.count = new_count;
        }
        self.version = version;
        let mut px: Arc<[u32]> = Arc::from(self.buf.as_slice());
        if let Some(slice) = Arc::get_mut(&mut px) {
            gfx::clip_image_corners(slice, pw, ph, x0, y0);
        }
        let img = Arc::new(Image::new(pw as u32, ph as u32, px));
        self.img = Some(img.clone());
        Some(img)
    }
}

fn darken(col: C, shade: f32) -> C {
    let f = |v: u8| ((v as f32 * shade).round() as u32).min(255);
    C((col.0 & 0xff00_0000) | (f(col.r()) << 16) | (f(col.g()) << 8) | f(col.b()))
}

/// Silence is transparent, then deep blue, cyan, green, amber and pink.
pub fn spectrogram_colour(norm: f32) -> C {
    const STOPS: [(f32, u32); 6] = [(0.00, 0x00081428), (0.18, 0x701a3fb0), (0.40, 0xc81f9fe6), (0.60, 0xe634e0a1), (0.80, 0xfffbbf24), (1.00, 0xffff5a7a)];
    let n = norm.clamp(0.0, 1.0);
    for i in 1..STOPS.len() {
        if n <= STOPS[i].0 {
            return lerp(C(STOPS[i - 1].1), C(STOPS[i].1), (n - STOPS[i - 1].0) / (STOPS[i].0 - STOPS[i - 1].0));
        }
    }
    C(STOPS[5].1)
}
