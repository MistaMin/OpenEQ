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
use openplugin::dri::goodlookindri::scene::{Point, Scene};
use std::cell::RefCell;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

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
    pub fn paint(&self, s: &mut Scene, r: R, sh: &Shared, source: i32, sample_rate: f32, tilt: f32, centre: f32) {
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
                gfx::fill_under(s, &path, bottom, alpha(col, 0.34), alpha(col, 0.02));
                gfx::polyline(s, &path, alpha(col, 0.16), 5.0);
                gfx::polyline(s, &path, alpha(col, 0.85), 1.5);
            }
        } else {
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
            let mut cut = vec![Point::new(r.0, top)];
            let mut deepest = 0.0f32;
            for b in 0..DISPLAY_BANDS {
                let db = sh.reduction.get(b);
                deepest = deepest.max(db);
                cut.push(Point::new(r.0 + r.2 * b as f32 / (DISPLAY_BANDS - 1) as f32, top + db.min(24.0) * px_per_db));
            }
            cut.push(Point::new(r.0 + r.2, top));
            let col = c(0xffb58cff);
            gfx::fill_polygon(s, &cut, alpha(col, 0.10), alpha(col, 0.55));
            // Only the hanging edge: the top of the curtain is the top of the plot.
            gfx::polyline(s, &cut[1..cut.len() - 1], alpha(col, 0.9), 1.2);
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
        gfx::fill(s, r, p.graph_background);
        if self.waterfall_count == 0 {
            return Self::waiting(s, r);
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
        let (fl, fw, fb, _) = geometry(0.0);
        let (bl, bw, bb, _) = geometry(1.0);
        s.fill_poly(vec![Point::new(fl, fb), Point::new(fl + fw, fb), Point::new(bl + bw, bb), Point::new(bl, bb)], alpha(c(0xff38bdf8), 0.015), alpha(c(0xff38bdf8), 0.07));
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
        for age in (0..self.waterfall_count).rev() {
            let idx = (self.waterfall_write + 2 * WATERFALL_DEPTH - 1 - age) % WATERFALL_DEPTH;
            let sl = &self.waterfall[idx];
            let (left, width, base, height) = geometry(age_t(age));
            let fade = 1.0 - 0.80 * age_t(age);
            let mut line = Vec::with_capacity(WATERFALL_COLUMNS);
            for (i, m) in sl.iter().enumerate() {
                let x = left + width * i as f32 / (WATERFALL_COLUMNS - 1) as f32;
                let norm = ((m - floor) / (MAX_DB - floor)).clamp(0.0, 1.0);
                line.push(Point::new(x, base - height * norm));
            }
            let mut fill = vec![Point::new(left, base)];
            fill.extend_from_slice(&line);
            fill.push(Point::new(left + width, base));
            s.fill_poly(fill.clone(), p.graph_background, p.graph_background);
            let a = if age == 0 { 0.42 } else { 0.20 } * fade;
            s.fill_poly(fill, alpha(c(0xff34e0a1), a), alpha(c(0xff1e4fd8), a * 0.55));
            if age == 0 {
                gfx::polyline(s, &line, alpha(c(0xff34e0a1), 0.30), 4.5);
                gfx::polyline(s, &line, c(0xff34e0a1), 1.8);
            } else {
                gfx::polyline(s, &line, alpha(c(0xff22b8f0), 0.75 * fade), 1.0);
            }
        }
        gfx::line(s, r.0, front_base, r.0 + r.2, front_base, alpha(c(0xffffffff), 0.22), 1.0);
        gfx::text(s, (r.0 + r.2 - 40.0, front_base + 3.0, 34.0, 12.0), "now", 9.0, c(0xff8a949b), Align::Right);
        let rng = display_settings().range_db;
        for k in 0..=3 {
            let db = -(rng / 3.0) * k as f32;
            let y = front_base - front_h * ((db - floor) / (MAX_DB - floor));
            gfx::text(s, (r.0 + r.2 - 44.0, y - 6.0, 40.0, 12.0), &format!("{} dB", db.round() as i32), 9.0, c(0xff8a949b), Align::Right);
        }
    }

    fn paint_spectrogram(&self, s: &mut Scene, r: R) {
        let p = theme::get();
        gfx::fill(s, r, p.graph_background);
        if self.spectro_count == 0 {
            return Self::waiting(s, r);
        }
        // One rectangle per cell is too many: rows are drawn as horizontal runs of equal colour.
        let rows = SPECTRO_ROWS;
        let row_h = r.3 / rows as f32;
        let col_w = r.2 / SPECTRO_COLUMNS as f32;
        for (ri, row) in self.spectro.iter().enumerate().take(self.spectro_count) {
            let y = r.1 + ri as f32 * row_h;
            let mut start = 0;
            while start < SPECTRO_COLUMNS {
                let q = (row[start] * 24.0) as i32;
                let mut end = start + 1;
                while end < SPECTRO_COLUMNS && (row[end] * 24.0) as i32 == q {
                    end += 1;
                }
                let col = mul_alpha(spectrogram_colour(row[start]), 0.88);
                if col.a() > 3 {
                    gfx::fill(s, (r.0 + start as f32 * col_w, y, (end - start) as f32 * col_w + 0.5, row_h + 0.5), col);
                }
                start = end;
            }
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
        let p = theme::get();
        gfx::fill(s, r, p.graph_background);
        if self.spectro_count == 0 {
            return Self::waiting(s, r);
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
        let (bl, bw, bb, _) = geometry(1.0);
        s.fill_poly(vec![Point::new(r.0, front_base), Point::new(r.0 + r.2, front_base), Point::new(bl + bw, bb), Point::new(bl, bb)], alpha(c(0xff1a3fb0), 0.03), alpha(c(0xff1a3fb0), 0.16));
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
        for age in (0..self.spectro_count).rev() {
            if age != 0 && ((self.terrain_tick - 1 - age as i64) & 1) != 0 {
                continue;
            }
            let ring = ((self.terrain_write as i64 - 1 - age as i64).rem_euclid(SPECTRO_ROWS as i64)) as usize;
            let levels = &self.terrain[ring * TERRAIN_COLUMNS..(ring + 1) * TERRAIN_COLUMNS];
            let t = age as f32 / SPECTRO_ROWS as f32;
            let (left, width, base, height) = geometry(t);
            let shade = 1.0 - 0.55 * t;
            let mut ridge = Vec::with_capacity(TERRAIN_COLUMNS);
            let mut peak = 0.0f32;
            for (ci, lv) in levels.iter().enumerate() {
                ridge.push(Point::new(left + width * ci as f32 / (TERRAIN_COLUMNS - 1) as f32, base - height * lv));
                peak = peak.max(*lv);
            }
            let mut fill = vec![Point::new(left, base)];
            fill.extend_from_slice(&ridge);
            fill.push(Point::new(left + width, base));
            s.fill_poly(fill.clone(), p.graph_background, p.graph_background);
            let top = darken(spectrogram_colour(peak.max(0.4)), shade);
            s.fill_poly(fill, top, alpha(darken(spectrogram_colour(0.18), shade), 0.35));
            if age == 0 {
                gfx::polyline(&mut *s, &ridge, alpha(spectrogram_colour(0.8), 0.5), 4.0);
                gfx::polyline(s, &ridge, alpha(c(0xffffffff), 0.9), 1.4);
            } else {
                gfx::polyline(s, &ridge, alpha(c(0xff000000), 0.28), 1.6);
                gfx::polyline(s, &ridge, alpha(c(0xffffffff), 0.10 * shade), 0.6);
            }
        }
        gfx::line(s, r.0, front_base, r.0 + r.2, front_base, alpha(c(0xffffffff), 0.22), 1.0);
        gfx::text(s, (r.0 + r.2 - 40.0, front_base + 3.0, 34.0, 12.0), "now", 9.0, c(0xff8a949b), Align::Right);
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
