//! Transient/tonal splitter (port of Source/SplitSeparator.h): median-filter separation on a
//! short-time spectrum with a soft mask. The tonal stream is the delayed input minus the transient
//! stream, so the two always sum to the delayed input. Buffers are sized in prepare().

use super::fft::{Cf, Fft};

pub const TIME_FRAMES: usize = 9;
pub const FUTURE_FRAMES: usize = 3;
pub const FREQUENCY_SPAN: usize = 13;
const TILE: usize = 16;

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub separation: f32,
    pub decay: f32,
    pub smoothing_ms: f32,
    pub source_scale: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { separation: 0.5, decay: 0.5, smoothing_ms: 5.0, source_scale: 1.0 }
    }
}

const MEDIAN9: [(usize, usize); 19] = [
    (0, 1), (2, 3), (0, 2), (1, 3), (1, 2), (4, 5), (6, 7), (4, 6), (5, 7), (5, 6),
    (0, 4), (2, 6), (2, 4), (1, 5), (3, 7), (3, 5), (3, 4), (4, 8), (3, 4),
];
const MEDIAN9_SLOT: usize = 4;
const MEDIAN13: [(usize, usize); 38] = [
    (0, 1), (2, 3), (0, 2), (1, 3), (1, 2), (4, 5), (6, 7), (4, 6), (5, 7), (5, 6),
    (0, 4), (2, 6), (2, 4), (1, 5), (3, 7), (3, 5), (1, 2), (3, 4), (5, 6), (8, 9),
    (10, 11), (8, 10), (9, 11), (9, 10), (8, 12), (10, 12), (9, 10), (11, 12), (4, 12),
    (4, 8), (2, 10), (6, 10), (6, 8), (1, 9), (5, 9), (3, 11), (3, 5), (5, 6),
];
const MEDIAN13_SLOT: usize = 6;

fn sort_rows<const R: usize>(rows: &mut [[f32; TILE]; R], net: &[(usize, usize)]) {
    for &(lo, hi) in net {
        for j in 0..TILE {
            let (a, b) = (rows[lo][j], rows[hi][j]);
            rows[lo][j] = a.min(b);
            rows[hi][j] = a.max(b);
        }
    }
}

pub struct SplitSeparator {
    sample_rate: f64,
    prepared: bool,
    fft_size: usize,
    hop: usize,
    bins: usize,
    latency: usize,
    delay_size: usize,
    newest: usize,
    seen: i64,
    transform: Option<Fft>,
    window: Vec<f32>,
    hop_scale: Vec<f32>,
    input: [Vec<f32>; 2],
    output: [Vec<f32>; 2],
    delay: [Vec<f32>; 2],
    spectra: [Vec<Vec<Cf>>; 2],
    magnitudes: Vec<Vec<f32>>,
    frame: Vec<Cf>,
    scratch: Vec<Cf>,
    raw_mask: Vec<f32>,
    held: Vec<f32>,
    mask: Vec<f32>,
    mirrored: Vec<f32>,
}

impl Default for SplitSeparator {
    fn default() -> Self {
        Self {
            sample_rate: 44100.0,
            prepared: false,
            fft_size: 1024,
            hop: 256,
            bins: 513,
            latency: 1023 + FUTURE_FRAMES * 256,
            delay_size: 2048,
            newest: 0,
            seen: 0,
            transform: None,
            window: Vec::new(),
            hop_scale: Vec::new(),
            input: [Vec::new(), Vec::new()],
            output: [Vec::new(), Vec::new()],
            delay: [Vec::new(), Vec::new()],
            spectra: [Vec::new(), Vec::new()],
            magnitudes: Vec::new(),
            frame: Vec::new(),
            scratch: Vec::new(),
            raw_mask: Vec::new(),
            held: Vec::new(),
            mask: Vec::new(),
            mirrored: Vec::new(),
        }
    }
}

impl SplitSeparator {
    pub fn prepare(&mut self, sample_rate: f64) {
        self.sample_rate = if sample_rate > 0.0 { sample_rate } else { 44100.0 };
        let order = (10 + (self.sample_rate / 48000.0).log2().round() as i32).clamp(10, 13) as u32;
        self.fft_size = 1 << order;
        self.hop = self.fft_size / 4;
        self.bins = self.fft_size / 2 + 1;
        self.latency = self.fft_size - 1 + FUTURE_FRAMES * self.hop;
        self.transform = Some(Fft::new(order));
        let n = self.fft_size;
        self.window = (0..n).map(|i| 0.5 * (1.0 - (std::f32::consts::TAU * i as f32 / n as f32).cos())).collect();
        self.hop_scale = vec![1.0; self.hop];
        for r in 0..self.hop {
            let mut sum = 0.0f32;
            for k in 0..n / self.hop {
                let w = self.window[r + k * self.hop];
                sum += w * w;
            }
            self.hop_scale[r] = if sum > 1.0e-8 { 1.0 / sum } else { 0.0 };
        }
        self.delay_size = (self.latency + 2).next_power_of_two();
        for ch in 0..2 {
            self.input[ch] = vec![0.0; n];
            self.output[ch] = vec![0.0; n * 2];
            self.delay[ch] = vec![0.0; self.delay_size];
            self.spectra[ch] = (0..TIME_FRAMES).map(|_| vec![Cf::default(); self.bins]).collect();
        }
        self.magnitudes = (0..TIME_FRAMES).map(|_| vec![0.0; self.bins]).collect();
        self.frame = vec![Cf::default(); n];
        self.scratch = vec![Cf::default(); n];
        self.raw_mask = vec![0.0; self.bins];
        self.mirrored = vec![0.0; self.bins + 2 * (FREQUENCY_SPAN / 2)];
        self.held = vec![0.0; self.bins];
        self.mask = vec![0.0; self.bins];
        self.reset();
        self.prepared = true;
    }

    pub fn reset(&mut self) {
        for ch in 0..2 {
            self.input[ch].fill(0.0);
            self.output[ch].fill(0.0);
            self.delay[ch].fill(0.0);
            for s in self.spectra[ch].iter_mut() {
                s.fill(Cf::default());
            }
        }
        for m in self.magnitudes.iter_mut() {
            m.fill(0.0);
        }
        self.held.fill(0.0);
        self.mask.fill(0.0);
        self.newest = 0;
        self.seen = 0;
    }

    pub fn latency_samples(&self) -> usize {
        self.latency
    }

    /// `in_right` None means mono; the right outputs are then left alone.
    #[allow(clippy::too_many_arguments)]
    pub fn process(&mut self, in_left: &[f32], in_right: Option<&[f32]>, t_left: &mut [f32], t_right: &mut [f32], s_left: &mut [f32], s_right: &mut [f32], n: usize, settings: &Settings) {
        if !self.prepared || n == 0 {
            return;
        }
        let stereo = in_right.is_some();
        // The rings and the hop are powers of two and `seen` is never negative: masking is `%`
        // without a 64-bit division per sample.
        let fmask = self.fft_size as i64 - 1;
        let hmask = self.hop as i64 - 1;
        let dmask = self.delay_size as i64 - 1;
        for i in 0..n {
            let ii = (self.seen & fmask) as usize;
            let di = (self.seen & dmask) as usize;
            self.input[0][ii] = in_left[i];
            self.delay[0][di] = in_left[i];
            if let Some(r) = in_right {
                self.input[1][ii] = r[i];
                self.delay[1][di] = r[i];
            }
            self.seen += 1;
            if self.seen & hmask == 0 {
                self.synthesise(stereo, settings);
            }
            let emit = self.seen - 1 - self.latency as i64;
            let tl = self.take_output(0, emit);
            let dry_l = if emit >= 0 { self.delay[0][(emit & dmask) as usize] } else { 0.0 };
            t_left[i] = tl;
            s_left[i] = dry_l - tl;
            if stereo {
                let tr = self.take_output(1, emit);
                let dry_r = if emit >= 0 { self.delay[1][(emit & dmask) as usize] } else { 0.0 };
                t_right[i] = tr;
                s_right[i] = dry_r - tr;
            }
        }
    }

    fn synthesise(&mut self, stereo: bool, s: &Settings) {
        self.newest = (self.newest + 1) % TIME_FRAMES;
        let newest = self.newest;
        self.analyse(0, newest);
        if stereo {
            self.analyse(1, newest);
        }
        let bins = self.bins;
        let (left, right, mags) = (&self.spectra[0][newest][..bins], &self.spectra[1][newest][..bins], &mut self.magnitudes[newest][..bins]);
        if stereo {
            for ((m, a), b) in mags.iter_mut().zip(left).zip(right) {
                *m = (a.norm_sqr() + b.norm_sqr()).sqrt();
            }
        } else {
            for (m, a) in mags.iter_mut().zip(left) {
                *m = a.norm_sqr().sqrt();
            }
        }
        let centre = (newest + TIME_FRAMES - FUTURE_FRAMES) % TIME_FRAMES;
        let bias = 2f32.powf((s.separation.clamp(0.0, 1.0) - 0.5) * 6.0) * s.source_scale.max(0.1);
        let bias2 = bias * bias;
        // The centre frame with `half` bins reflected about each end.
        let half = FREQUENCY_SPAN / 2;
        let (src, mirrored) = (&self.magnitudes[centre][..bins], &mut self.mirrored[..bins + 2 * half]);
        mirrored[half..half + bins].copy_from_slice(src);
        for j in 0..half {
            mirrored[j] = src[half - j];
            mirrored[half + bins + j] = src[bins - 2 - j];
        }
        let mut start = 0;
        while start < bins {
            let count = TILE.min(bins - start);
            let mut over_time = [[0.0f32; TILE]; TIME_FRAMES];
            let mut over_freq = [[0.0f32; TILE]; FREQUENCY_SPAN];
            // Full tiles copy a constant length (inlined); only the last one is partial.
            if count == TILE {
                for (row, m) in over_time.iter_mut().zip(&self.magnitudes) {
                    row.copy_from_slice(&m[start..start + TILE]);
                }
                for (k, row) in over_freq.iter_mut().enumerate() {
                    row.copy_from_slice(&self.mirrored[start + k..start + k + TILE]);
                }
            } else {
                for (row, m) in over_time.iter_mut().zip(&self.magnitudes) {
                    row[..count].copy_from_slice(&m[start..start + count]);
                }
                for (k, row) in over_freq.iter_mut().enumerate() {
                    row[..count].copy_from_slice(&self.mirrored[start + k..start + k + count]);
                }
            }
            sort_rows(&mut over_time, &MEDIAN9);
            sort_rows(&mut over_freq, &MEDIAN13);
            for j in 0..count {
                let tonal = over_time[MEDIAN9_SLOT][j];
                let transient = over_freq[MEDIAN13_SLOT][j];
                let tp = transient * transient;
                let sp = tonal * tonal * bias2;
                self.raw_mask[start + j] = tp / (tp + sp + 1.0e-20);
            }
            start += TILE;
        }
        let hop_seconds = self.hop as f64 / self.sample_rate;
        let decay_seconds = 0.150 * s.decay as f64 * s.decay as f64;
        let hold = if decay_seconds > 1.0e-4 { (-hop_seconds / decay_seconds).exp() as f32 } else { 0.0 };
        let smooth_seconds = s.smoothing_ms as f64 * 0.001;
        let fall = if smooth_seconds > 1.0e-4 { (-hop_seconds / smooth_seconds).exp() as f32 } else { 0.0 };
        let rise = if smooth_seconds > 1.0e-4 { (-4.0 * hop_seconds / smooth_seconds).exp() as f32 } else { 0.0 };
        let (raw, held, mask) = (&self.raw_mask[..bins], &mut self.held[..bins], &mut self.mask[..bins]);
        for b in 0..bins {
            let below = raw[b.saturating_sub(1)];
            let above = raw[(b + 1).min(bins - 1)];
            let blurred = 0.25 * below + 0.5 * raw[b] + 0.25 * above;
            held[b] = blurred.max(held[b] * hold);
            let c = if held[b] > mask[b] { rise } else { fall };
            mask[b] = held[b] + c * (mask[b] - held[b]);
        }
        let frame_start = self.seen - self.fft_size as i64 - (FUTURE_FRAMES * self.hop) as i64;
        self.add_frame(0, centre, frame_start);
        if stereo {
            self.add_frame(1, centre, frame_start);
        }
    }

    fn analyse(&mut self, ch: usize, slot: usize) {
        let (n, hop) = (self.fft_size, self.hop);
        let start = self.seen - n as i64;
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
            fft.forward_into(&self.frame, &mut self.scratch);
        }
        let bins = self.bins;
        self.spectra[ch][slot][..bins].copy_from_slice(&self.scratch[..bins]);
    }

    fn add_frame(&mut self, ch: usize, slot: usize, frame_start: i64) {
        let (n, bins, hop) = (self.fft_size, self.bins, self.hop);
        let (spectrum, mask, scratch) = (&self.spectra[ch][slot][..bins], &self.mask[..bins], &mut self.scratch[..n]);
        for b in 0..bins {
            scratch[b] = spectrum[b] * mask[b];
            if b > 0 && b < n / 2 {
                scratch[n - b] = scratch[b].conj();
            }
        }
        let Some(fft) = self.transform.as_mut() else { return };
        fft.inverse_unscaled_into(&self.scratch, &mut self.frame);
        let unscale = fft.inverse_scale();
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
