//! Resonance suppressor (port of Source/ResonanceEngine.h). For every bin it measures how far the
//! level stands above a smoothed copy of the spectrum and turns down only that excess. Hann windows,
//! 4x overlap. process() does not allocate.

use super::fft::{Cf, Fft};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

pub const MAX_FOCUS: usize = 24;
pub const DISPLAY_BANDS: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Focus {
    pub hz: f32,
    pub amount: f32,
    pub q: f32,
}

impl Default for Focus {
    fn default() -> Self {
        Self { hz: 1000.0, amount: 0.0, q: 1.0 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub depth: f32,
    pub sharpness: f32,
    pub selectivity: f32,
    pub attack: f32,
    pub release: f32,
    pub floor_db: f32,
    pub centre_hz: f32,
    pub width_octaves: f32,
    pub mix: f32,
    pub link: f32,
    pub hard: bool,
    pub delta: bool,
    pub mid_side: bool,
    pub focus: [Focus; MAX_FOCUS],
    pub focus_count: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            depth: 0.0,
            sharpness: 0.5,
            selectivity: 0.35,
            attack: 0.2,
            release: 0.3,
            floor_db: -80.0,
            centre_hz: 3000.0,
            width_octaves: 10.0,
            mix: 1.0,
            link: 1.0,
            hard: false,
            delta: false,
            mid_side: false,
            focus: [Focus::default(); MAX_FOCUS],
            focus_count: 0,
        }
    }
}

pub fn display_band_hz(band: usize) -> f32 {
    20.0 * 1000f32.powf(band as f32 / (DISPLAY_BANDS - 1) as f32)
}

/// The reduction readout, shared with the editor.
pub struct ReductionDisplay(pub [AtomicU32; DISPLAY_BANDS]);

impl Default for ReductionDisplay {
    fn default() -> Self {
        Self(std::array::from_fn(|_| AtomicU32::new(0)))
    }
}

impl ReductionDisplay {
    pub fn get(&self, band: usize) -> f32 {
        f32::from_bits(self.0[band.min(DISPLAY_BANDS - 1)].load(Ordering::Relaxed))
    }
    fn set(&self, band: usize, v: f32) {
        self.0[band].store(v.to_bits(), Ordering::Relaxed);
    }
}

pub struct ResonanceEngine {
    sample_rate: f64,
    fft_size: usize,
    hop: usize,
    bins: usize,
    prepared: bool,
    detector_primed: bool,
    magnitude_scale: f32,
    hop_seconds: f32,
    detector_coef: f32,
    seen: i64,
    transform: Option<Fft>,
    window: Vec<f32>,
    hop_scale: Vec<f32>,
    /// Each bin's first and last bin of the cuts' smoothing at the spread `spread_key` holds.
    spread_range: Vec<(u32, u32)>,
    spread_key: Option<u64>,
    prefix: Vec<f64>,
    /// The running sum of capped levels, apart from `prefix` so each fills while the other is read.
    capped_prefix: Vec<f64>,
    envelope_low: Vec<usize>,
    envelope_high: Vec<usize>,
    bin_band: Vec<i32>,
    input: [Vec<f32>; 4],
    output: [Vec<f32>; 2],
    detector: [Vec<f32>; 2],
    level_db: [Vec<f32>; 2],
    wanted: [Vec<f32>; 2],
    reduction: [Vec<f32>; 2],
    spectrum: [Vec<Cf>; 4],
    /// Time-domain frame for and from the transforms.
    frame: Vec<Cf>,
    focus_weight: Vec<f32>,
    focus_cached: [Focus; MAX_FOCUS],
    focus_cached_count: i32,
    pub display: Arc<ReductionDisplay>,
}

impl Default for ResonanceEngine {
    fn default() -> Self {
        Self {
            sample_rate: 44100.0,
            fft_size: 2048,
            hop: 512,
            bins: 1025,
            prepared: false,
            detector_primed: false,
            magnitude_scale: 1.0,
            hop_seconds: 0.01,
            detector_coef: 0.5,
            seen: 0,
            transform: None,
            window: Vec::new(),
            hop_scale: Vec::new(),
            spread_range: Vec::new(),
            spread_key: None,
            prefix: Vec::new(),
            capped_prefix: Vec::new(),
            envelope_low: Vec::new(),
            envelope_high: Vec::new(),
            bin_band: Vec::new(),
            input: Default::default(),
            output: Default::default(),
            detector: Default::default(),
            level_db: Default::default(),
            wanted: Default::default(),
            reduction: Default::default(),
            spectrum: Default::default(),
            frame: Vec::new(),
            focus_weight: Vec::new(),
            focus_cached: [Focus::default(); MAX_FOCUS],
            focus_cached_count: -1,
            display: Arc::new(ReductionDisplay::default()),
        }
    }
}

impl ResonanceEngine {
    /// An engine whose readout is `display` (the one the editor already holds).
    pub fn with_display(display: Arc<ReductionDisplay>) -> Self {
        Self { display, ..Default::default() }
    }

    pub fn prepare(&mut self, sample_rate: f64) {
        self.sample_rate = if sample_rate > 0.0 { sample_rate } else { 44100.0 };
        let order: u32 = if self.sample_rate <= 50000.0 {
            11
        } else if self.sample_rate <= 100000.0 {
            12
        } else {
            13
        };
        self.fft_size = 1 << order;
        let n = self.fft_size;
        self.hop = n / 4;
        self.bins = n / 2 + 1;
        let bins = self.bins;
        self.transform = Some(Fft::new(order));
        self.window = (0..n).map(|i| 0.5 * (1.0 - (std::f32::consts::TAU * i as f32 / n as f32).cos())).collect();
        let window_sum: f64 = self.window.iter().map(|&w| w as f64).sum();
        self.magnitude_scale = (2.0 / window_sum) as f32;
        self.hop_scale = vec![1.0; self.hop];
        for r in 0..self.hop {
            let mut sum = 0.0f32;
            for k in 0..n / self.hop {
                let w = self.window[r + k * self.hop];
                sum += w * w;
            }
            self.hop_scale[r] = if sum > 1.0e-8 { 1.0 / sum } else { 0.0 };
        }
        for r in self.input.iter_mut() {
            *r = vec![0.0; n];
        }
        for r in self.output.iter_mut() {
            *r = vec![0.0; n * 2];
        }
        for s in self.spectrum.iter_mut() {
            *s = vec![Cf::default(); n];
        }
        self.frame = vec![Cf::default(); n];
        self.focus_weight = vec![1.0; bins];
        self.focus_cached = [Focus::default(); MAX_FOCUS];
        self.focus_cached_count = -1;
        for v in self.detector.iter_mut() {
            *v = vec![0.0; bins];
        }
        for v in self.level_db.iter_mut() {
            *v = vec![-200.0; bins];
        }
        for v in self.wanted.iter_mut() {
            *v = vec![0.0; bins];
        }
        for v in self.reduction.iter_mut() {
            *v = vec![0.0; bins];
        }
        self.prefix = vec![0.0; bins + 1];
        self.capped_prefix = vec![0.0; bins + 1];
        self.spread_range = vec![(0, 0); bins];
        self.spread_key = None;
        self.envelope_low = vec![0; bins];
        self.envelope_high = vec![0; bins];
        let down = 2f64.powf(-0.6);
        let up = 2f64.powf(0.6);
        for k in 0..bins {
            let mut lo = (k as f64 * down).floor() as i64;
            let mut hi = (k as f64 * up).ceil() as i64;
            if hi - lo < 8 {
                lo = k as i64 - 4;
                hi = k as i64 + 4;
            }
            self.envelope_low[k] = lo.clamp(1, bins as i64 - 1) as usize;
            self.envelope_high[k] = hi.clamp(1, bins as i64 - 1) as usize;
        }
        self.bin_band = vec![-1; bins];
        for k in 0..bins {
            let hz = (k as f64 * self.sample_rate / n as f64).max(1.0);
            let pos = (hz / 20.0).ln() / 1000f64.ln() * (DISPLAY_BANDS - 1) as f64;
            self.bin_band[k] = if !(20.0..=20000.0).contains(&hz) { -1 } else { (pos.round() as i32).clamp(0, DISPLAY_BANDS as i32 - 1) };
        }
        self.hop_seconds = (self.hop as f64 / self.sample_rate) as f32;
        self.detector_coef = (-self.hop_seconds / 0.02).exp();
        self.reset();
        self.prepared = true;
    }

    pub fn reset(&mut self) {
        for r in self.input.iter_mut() {
            r.fill(0.0);
        }
        for r in self.output.iter_mut() {
            r.fill(0.0);
        }
        for v in self.detector.iter_mut() {
            v.fill(0.0);
        }
        for v in self.reduction.iter_mut() {
            v.fill(0.0);
        }
        for b in 0..DISPLAY_BANDS {
            self.display.set(b, 0.0);
        }
        self.seen = 0;
        self.detector_primed = false;
    }

    pub fn latency_samples(&self) -> usize {
        self.fft_size - 1
    }

    pub fn process(&mut self, left: &mut [f32], mut right: Option<&mut [f32]>, n: usize, s: &Settings, side_left: Option<&[f32]>, side_right: Option<&[f32]>) {
        if !self.prepared || n == 0 {
            return;
        }
        let stereo = right.is_some();
        let keyed = side_left.is_some();
        // The rings and the hop are powers of two and `seen` is never negative: masking is `%`
        // without a 64-bit division per sample.
        let fmask = self.fft_size as i64 - 1;
        let hmask = self.hop as i64 - 1;
        for i in 0..n {
            let slot = (self.seen & fmask) as usize;
            self.input[0][slot] = left[i];
            if let Some(r) = right.as_deref() {
                self.input[1][slot] = r[i];
            }
            self.input[2][slot] = side_left.map(|x| x[i]).unwrap_or(0.0);
            self.input[3][slot] = match (side_left, side_right) {
                (Some(_), Some(r)) => r[i],
                (Some(l), None) => l[i],
                _ => 0.0,
            };
            self.seen += 1;
            if self.seen & hmask == 0 {
                self.process_frame(stereo, keyed, s);
            }
            let emit = self.seen - 1 - self.latency_samples() as i64;
            left[i] = self.take_output(0, emit);
            if let Some(r) = right.as_deref_mut() {
                r[i] = self.take_output(1, emit);
            }
        }
    }

    fn process_frame(&mut self, stereo: bool, keyed: bool, s: &Settings) {
        let channels = if stereo { 2 } else { 1 };
        let mid_side = stereo && s.mid_side;
        for ch in 0..channels {
            self.analyse(ch);
        }
        if keyed {
            for ch in 0..channels {
                self.analyse(2 + ch);
            }
        }
        let n = self.fft_size;
        let bins = self.bins;
        if mid_side {
            let [a, b, c, d] = &mut self.spectrum;
            to_mid_side(a, b, bins);
            if keyed {
                to_mid_side(c, d, bins);
            }
        }
        self.update_focus(s);

        let depth = s.depth.clamp(0.0, 1.0);
        let sharpness = s.sharpness.clamp(0.0, 1.0);
        let knee = 1.0 + 8.0 * s.selectivity.clamp(0.0, 1.0);
        let ceiling = 4.0 + 14.0 * depth;
        let ratio = (if s.hard { 3.0 } else { 1.5 }) * depth;
        let half_width = s.width_octaves.max(0.05) * 0.5;
        let centre = s.centre_hz.clamp(20.0, 20000.0);
        let spread = 2f64.powf(0.5 * (0.4 + (0.03 - 0.4) * sharpness as f64)) - 1.0;
        // The smoothing's ranges depend on the spread alone: both channels, and every frame until
        // the sharpness moves, share them.
        if self.spread_key != Some(spread.to_bits()) {
            self.spread_key = Some(spread.to_bits());
            for k in 1..bins {
                let reach = ((k as f64 * spread).round() as i64).max(1) as usize;
                let lo = k.saturating_sub(reach).max(1);
                let hi = (bins - 1).min(k + reach);
                self.spread_range[k] = (lo as u32, hi as u32);
            }
        }

        // Slices bound once, so the per-bin loops neither reload each buffer from `self` nor check
        // every index; prefix[k + 1] = prefix[k] + x becomes a running sum from prefix[0] = 0.0.
        let (primed, scale, coef, rate) = (self.detector_primed, self.magnitude_scale, self.detector_coef, self.sample_rate);
        let (lows, highs, focus) = (&self.envelope_low[..bins], &self.envelope_high[..bins], &self.focus_weight[..bins]);
        let (prefix, capped, ranges) = (&mut self.prefix[..bins + 1], &mut self.capped_prefix[..bins + 1], &self.spread_range[..bins]);
        prefix[0] = 0.0;
        capped[0] = 0.0;
        for ch in 0..channels {
            let spectrum = &self.spectrum[if keyed { 2 + ch } else { ch }][..bins];
            let detector = &mut self.detector[ch][..bins];
            let level_db = &mut self.level_db[ch][..bins];
            let wanted = &mut self.wanted[ch][..bins];
            let mut sum = 0.0f64;
            for (((x, p), level), next) in spectrum.iter().zip(detector.iter_mut()).zip(level_db.iter_mut()).zip(&mut prefix[1..]) {
                let mag = x.norm() * scale;
                let instant = mag * mag;
                *p = if primed { instant + (*p - instant) * coef } else { instant };
                *level = 10.0 * (*p + 1.0e-20).log10();
                sum += *level as f64;
                *next = sum;
            }
            // Each bin's envelope, a mean of `prefix`, goes straight into the running sum of capped
            // levels in `capped`: one loop, so the sum's chain of additions waits on nothing else.
            // Bin 0 takes bin 1's envelope.
            let mean = |k: usize| ((prefix[highs[k] + 1] - prefix[lows[k]]) / (highs[k] - lows[k] + 1) as f64) as f32;
            let first = mean(1);
            let mut sum = 0.0f64;
            for (k, (level, next)) in level_db.iter().zip(&mut capped[1..]).enumerate() {
                let envelope = if k == 0 { first } else { mean(k) };
                sum += level.min(envelope + 2.0) as f64;
                *next = sum;
            }
            // The same the other way round: each cut, from means of `capped`, goes straight into
            // the running sum of cuts in `prefix`, which starts by adding wanted[0] = 0 to 0.
            wanted[0] = 0.0;
            let mut sum = 0.0f64;
            prefix[1] = sum;
            for k in 1..bins {
                let (lo, hi) = (lows[k], highs[k]);
                let surroundings = ((capped[hi + 1] - capped[lo]) / (hi - lo + 1) as f64) as f32;
                let level = level_db[k];
                let excess = level - surroundings - knee;
                let mut cut = 0.0f32;
                if excess > 0.0 && depth > 0.0 {
                    cut = if s.hard { 40f32.min(ratio * excess) } else { ceiling * (ratio * excess / ceiling).tanh() };
                    let hz = (k as f64 * rate / n as f64) as f32;
                    let distance = (hz.max(1.0) / centre).log2().abs();
                    let region = if distance <= half_width { 1.0 } else { (1.0 - (distance - half_width) * 2.0).max(0.0) };
                    let audible = ((level - s.floor_db) * 0.1).clamp(0.0, 1.0);
                    cut = 40f32.min(cut * region * audible * focus[k]);
                }
                wanted[k] = cut;
                sum += cut as f64;
                prefix[k + 1] = sum;
            }
            // `prefix` holds the cuts as they were: each smoothed cut can replace its own at once.
            for k in 1..bins {
                let (lo, hi) = (ranges[k].0 as usize, ranges[k].1 as usize);
                wanted[k] = ((prefix[hi + 1] - prefix[lo]) / (hi - lo + 1) as f64) as f32;
            }
        }
        self.detector_primed = true;

        if stereo && s.link > 0.0 {
            let link = s.link.min(1.0);
            let [w0, w1] = &mut self.wanted;
            for (a, b) in w0[1..bins].iter_mut().zip(&mut w1[1..bins]) {
                let deeper = a.max(*b);
                *a += (deeper - *a) * link;
                *b += (deeper - *b) * link;
            }
        }

        let attack_s = 0.001 * 500f32.powf(s.attack.clamp(0.0, 1.0));
        let release_s = 0.02 * 100f32.powf(s.release.clamp(0.0, 1.0));
        let ac = (-self.hop_seconds / attack_s).exp();
        let rc = (-self.hop_seconds / release_s).exp();
        let mix = s.mix.clamp(0.0, 1.0);
        let mut shown = [0.0f32; DISPLAY_BANDS];
        let bin_band = &self.bin_band[..bins];
        for ch in 0..channels {
            let (wanted, reduction, spec) = (&self.wanted[ch][..bins], &mut self.reduction[ch][..bins], &mut self.spectrum[ch][..n]);
            // The band being maxed stays in a register while consecutive bins share it (the same
            // max sequence, without a store-to-load round trip per bin).
            let (mut open, mut peak) = (-1i32, 0.0f32);
            for k in 0..bins {
                let target = wanted[k];
                let cur = &mut reduction[k];
                let c = if target > *cur { ac } else { rc };
                *cur = target + (*cur - target) * c;
                let cut_gain = (-0.115_129_255 * *cur).exp();
                let gain = if s.delta { 1.0 - cut_gain } else { 1.0 + (cut_gain - 1.0) * mix };
                spec[k] *= gain;
                if k > 0 && k < n / 2 {
                    spec[n - k] = spec[k].conj();
                }
                let band = bin_band[k];
                if band != open {
                    if open >= 0 {
                        shown[open as usize] = peak;
                    }
                    open = band;
                    if band >= 0 {
                        peak = shown[band as usize];
                    }
                }
                if band >= 0 {
                    peak = peak.max(*cur);
                }
            }
            if open >= 0 {
                shown[open as usize] = peak;
            }
        }
        if mid_side {
            let [a, b, _, _] = &mut self.spectrum;
            to_left_right(a, b, bins, n);
        }
        for ch in 0..channels {
            self.add_frame(ch);
        }
        let mut last = 0.0f32;
        let mut last_band: i32 = -1;
        for k in 1..bins {
            let band = self.bin_band[k];
            if band < 0 {
                continue;
            }
            for fill in (last_band + 1)..band {
                shown[fill as usize] = last.max(shown[band as usize]);
            }
            last = shown[band as usize];
            last_band = band;
        }
        for (b, v) in shown.iter().enumerate() {
            self.display.set(b, *v);
        }
    }

    fn update_focus(&mut self, s: &Settings) {
        let count = s.focus_count.min(MAX_FOCUS);
        let mut same = count as i32 == self.focus_cached_count;
        for i in 0..count {
            if !same {
                break;
            }
            same = s.focus[i] == self.focus_cached[i];
        }
        if same {
            return;
        }
        self.focus_cached_count = count as i32;
        self.focus_cached = s.focus;
        for k in 0..self.bins {
            let hz = ((k as f64 * self.sample_rate / self.fft_size as f64) as f32).max(1.0);
            let mut oct = 0.0f32;
            for f in &s.focus[..count] {
                let sigma = (0.7 / f.q.max(0.05)).clamp(0.06, 2.5);
                let distance = (hz / f.hz.clamp(20.0, 20000.0)).log2() / sigma;
                oct += 2.0 * f.amount.clamp(-1.0, 1.0) * (-0.5 * distance * distance).exp();
            }
            self.focus_weight[k] = 2f32.powf(oct.clamp(-4.0, 4.0));
        }
    }

    fn analyse(&mut self, ch: usize) {
        let n = self.fft_size;
        let start = self.seen - n as i64;
        let hop = self.hop;
        // Frames start on a hop and the ring is whole hops long, so each hop of the frame is one
        // contiguous run of the ring, wholly before the stream started or wholly after.
        debug_assert_eq!(start % hop as i64, 0);
        let input = &self.input[ch][..n];
        for ((frame, window), c) in self.frame[..n].chunks_exact_mut(hop).zip(self.window[..n].chunks_exact(hop)).zip(0..) {
            let t = start + (c * hop) as i64;
            if t < 0 {
                for (f, &w) in frame.iter_mut().zip(window) {
                    *f = Cf::new(0.0 * w, 0.0);
                }
            } else {
                let p = (t & (n as i64 - 1)) as usize;
                for ((f, &w), &x) in frame.iter_mut().zip(window).zip(&input[p..p + hop]) {
                    *f = Cf::new(x * w, 0.0);
                }
            }
        }
        if let Some(fft) = self.transform.as_mut() {
            fft.forward_into(&self.frame, &mut self.spectrum[ch]);
        }
    }

    fn add_frame(&mut self, ch: usize) {
        let n = self.fft_size;
        let Some(fft) = self.transform.as_mut() else { return };
        fft.inverse_unscaled_into(&self.spectrum[ch], &mut self.frame);
        let unscale = fft.inverse_scale();
        let frame_start = self.seen - n as i64;
        let hop = self.hop;
        // As in `analyse`: whole hops, each contiguous in the ring, so hop_scale runs from its start.
        debug_assert_eq!(frame_start % hop as i64, 0);
        let output = &mut self.output[ch];
        let ring_mask = output.len() as i64 - 1;
        for ((frame, window), c) in self.frame[..n].chunks_exact(hop).zip(self.window[..n].chunks_exact(hop)).zip(0..) {
            let t = frame_start + (c * hop) as i64;
            if t < 0 {
                continue;
            }
            let p = (t & ring_mask) as usize;
            for (((o, f), &w), &h) in output[p..p + hop].iter_mut().zip(frame).zip(window).zip(&self.hop_scale[..hop]) {
                *o += f.re * unscale * w * h;
            }
        }
    }

    fn take_output(&mut self, ch: usize, t: i64) -> f32 {
        if t < 0 {
            return 0.0;
        }
        let ring = &mut self.output[ch];
        let idx = (t & (ring.len() as i64 - 1)) as usize;
        let s = ring[idx];
        ring[idx] = 0.0;
        s
    }
}

fn to_mid_side(a: &mut [Cf], b: &mut [Cf], bins: usize) {
    for k in 0..bins {
        let (l, r) = (a[k], b[k]);
        a[k] = (l + r) * 0.5;
        b[k] = (l - r) * 0.5;
    }
}

fn to_left_right(a: &mut [Cf], b: &mut [Cf], bins: usize, n: usize) {
    for k in 0..bins {
        let (m, s) = (a[k], b[k]);
        a[k] = m + s;
        b[k] = m - s;
        if k > 0 && k < n / 2 {
            a[n - k] = a[k].conj();
            b[n - k] = b[k].conj();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoothing_ranges_follow_the_sharpness() {
        let mut e = ResonanceEngine::default();
        e.prepare(48000.0);
        let mut s = Settings { depth: 0.5, ..Default::default() };
        let mut left: Vec<f32> = (0..4096).map(|i| (i as f32 * 0.07).sin() * 0.5).collect();
        for sharpness in [0.2, 0.9, 0.2] {
            s.sharpness = sharpness;
            e.process(&mut left, None, 4096, &s, None, None);
            let spread = 2f64.powf(0.5 * (0.4 + (0.03 - 0.4) * sharpness as f64)) - 1.0;
            for k in 1..e.bins {
                let reach = ((k as f64 * spread).round() as i64).max(1) as usize;
                let want = (k.saturating_sub(reach).max(1) as u32, (e.bins - 1).min(k + reach) as u32);
                assert_eq!(e.spread_range[k], want, "sharpness {sharpness}, bin {k}");
            }
        }
    }
}
