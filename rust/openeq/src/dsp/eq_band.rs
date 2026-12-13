//! Audio-thread filter state for one band (port of Source/EQBand.h).
//! The biquad cascade runs in double; samples enter and leave as f32. Allocation-free.

use super::response_model::{self as rm, FilterType, NormalizedStage, StereoMode, MAX_STAGES};

pub const NUM_LANES: usize = 4; // 0/1 = left/mid, right/side; 2/3 = the split second path
pub const MAX_CHUNK: usize = 512;

#[inline]
fn snap_to_zero(x: &mut f64) {
    if !(*x < -1.0e-8 || *x > 1.0e-8) {
        *x = 0.0;
    }
}

#[derive(Clone, Copy, Default)]
struct Dd {
    hi: f64,
    lo: f64,
}

fn quick_two_sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    Dd { hi: s, lo: b - (s - a) }
}
fn two_sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    let bb = s - a;
    Dd { hi: s, lo: (a - (s - bb)) + (b - bb) }
}
fn dd_add(a: Dd, b: Dd) -> Dd {
    let mut s = two_sum(a.hi, b.hi);
    s.lo += a.lo + b.lo;
    quick_two_sum(s.hi, s.lo)
}
fn dd_scale(a: Dd, b: f64) -> Dd {
    let p = a.hi * b;
    let e = a.hi.mul_add(b, -p);
    quick_two_sum(p, e + a.lo * b)
}

#[derive(Clone, Copy, Default)]
struct DdState {
    z1: Dd,
    z2: Dd,
}

pub struct EqBand {
    ultra: bool,
    dd_coefficients: [[f64; 5]; MAX_STAGES],
    dd_state: [[DdState; MAX_STAGES]; NUM_LANES],
    /// Installed, normalised coefficients b0 b1 b2 a1 a2.
    coeffs: [[f64; 5]; MAX_STAGES],
    biquad_state: [[[f64; 2]; MAX_STAGES]; NUM_LANES],
    scratch: [[f64; MAX_CHUNK]; NUM_LANES],
    applied_type: FilterType,
    applied_frequency: f32,
    applied_gain: f32,
    applied_q: f32,
    applied_slope: i32,
    stereo_mode: StereoMode,
    pan: f32,
    active_stage_count: usize,
    active: bool,
    coefficients_ready: bool,
    sample_rate: f64,
    digital_plus_steps: i32,
    /// Every input of the installed design. The check above compares the designed q and frequency,
    /// which several types change, so it misses for them on every call: repeated inputs end here.
    design_key: Option<(FilterType, u32, u32, u32, i32, i32, u64)>,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            ultra: false,
            dd_coefficients: [[0.0; 5]; MAX_STAGES],
            dd_state: [[DdState::default(); MAX_STAGES]; NUM_LANES],
            coeffs: [[1.0, 0.0, 0.0, 0.0, 0.0]; MAX_STAGES],
            biquad_state: [[[0.0; 2]; MAX_STAGES]; NUM_LANES],
            scratch: [[0.0; MAX_CHUNK]; NUM_LANES],
            applied_type: FilterType::Bell,
            applied_frequency: -1.0,
            applied_gain: 0.0,
            applied_q: 1.0,
            applied_slope: 12,
            stereo_mode: StereoMode::Stereo,
            pan: 0.0,
            active_stage_count: 1,
            active: true,
            coefficients_ready: false,
            sample_rate: 44100.0,
            digital_plus_steps: 0,
            design_key: None,
        }
    }
}

fn normalise(raw: &rm::Raw) -> [f64; 5] {
    let inv = if raw[3].abs() > 1.0e-300 { 1.0 / raw[3] } else { 0.0 };
    [raw[0] * inv, raw[1] * inv, raw[2] * inv, raw[4] * inv, raw[5] * inv]
}

impl EqBand {
    pub fn prepare(&mut self, sample_rate: f64) {
        self.sample_rate = sample_rate;
        let sr = if sample_rate > 0.0 { sample_rate } else { 44100.0 };
        let unity = normalise(&rm::coeffs::peak(sr, 1000.0, 1.0, 1.0, false));
        self.coeffs = [unity; MAX_STAGES];
        self.reset_state();
        self.coefficients_ready = false;
        self.applied_frequency = -1.0;
    }

    pub fn reset_state(&mut self) {
        self.biquad_state = [[[0.0; 2]; MAX_STAGES]; NUM_LANES];
        self.dd_state = [[DdState::default(); MAX_STAGES]; NUM_LANES];
    }

    /// Installs this design. Returns false when it matches what is installed already.
    pub fn apply_if_changed(&mut self, ty: FilterType, frequency: f32, gain_db: f32, q: f32, slope_db: i32) -> bool {
        if self.sample_rate <= 0.0 {
            return false;
        }
        let frequency = rm::clamp_frequency(frequency, self.sample_rate);
        let q = rm::clamp_q(q);
        if self.coefficients_ready
            && ty == self.applied_type
            && slope_db == self.applied_slope
            && rm::same_bits(frequency, self.applied_frequency)
            && rm::same_bits(gain_db, self.applied_gain)
            && rm::same_bits(q, self.applied_q)
        {
            return false;
        }
        // Same inputs, same stages and stage count: no topology change, so no state reset to repeat.
        let key = (ty, frequency.to_bits(), gain_db.to_bits(), q.to_bits(), slope_db, self.digital_plus_steps, self.sample_rate.to_bits());
        if self.coefficients_ready && self.design_key == Some(key) {
            return false;
        }
        self.design_key = Some(key);
        let mut designed = rm::design_band_t(ty, frequency, gain_db, q, slope_db, self.sample_rate);
        let mut to_write = designed.stage_count.clamp(1, MAX_STAGES);

        if self.digital_plus_steps > 0 && to_write < MAX_STAGES {
            let mut ex1 = [0.0f64; MAX_STAGES];
            let mut ex2 = [0.0f64; MAX_STAGES];
            let mut i = 0;
            while i < designed.stage_count && to_write < MAX_STAGES {
                let mut existing = 0;
                let mut step = 0;
                while step < self.digital_plus_steps && to_write < MAX_STAGES {
                    let (d1, d2) = rm::digital_plus_all_pass_coefficients(&designed.raw[i], designed.frequency, self.sample_rate, 0.5, 2.0, &ex1[..existing], &ex2[..existing]);
                    ex1[existing] = d1;
                    ex2[existing] = d2;
                    existing += 1;
                    designed.raw[to_write] = [d2, d1, 1.0, 1.0, d1, d2];
                    to_write += 1;
                    step += 1;
                }
                i += 1;
            }
        }

        let topology_changed = !self.coefficients_ready
            || ty != self.applied_type
            || to_write != self.active_stage_count
            || (rm::is_cut(ty) && slope_db != self.applied_slope);

        for i in 0..to_write {
            let n = normalise(&designed.raw[i]);
            self.coeffs[i] = n;
            self.dd_coefficients[i] = n;
        }
        self.active_stage_count = to_write;
        self.applied_type = ty;
        self.applied_slope = slope_db;
        self.applied_frequency = designed.frequency;
        self.applied_gain = gain_db;
        self.applied_q = designed.q;
        self.coefficients_ready = true;
        if topology_changed {
            self.reset_state();
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_parameters(&mut self, ty: FilterType, frequency: f32, gain_db: f32, q: f32, slope_db: i32, mode: StereoMode, active: bool) {
        self.stereo_mode = mode;
        self.active = active;
        self.apply_if_changed(ty, frequency, gain_db, q, slope_db);
    }

    pub fn set_stereo_mode(&mut self, m: StereoMode) {
        self.stereo_mode = m;
    }
    pub fn set_pan(&mut self, p: f32) {
        self.pan = if p.is_nan() { 0.0 } else { p.clamp(-1.0, 1.0) };
    }
    pub fn pan(&self) -> f32 {
        self.pan
    }
    pub fn set_ultra_precision(&mut self, on: bool) {
        if on == self.ultra {
            return;
        }
        self.ultra = on;
        self.reset_state();
    }
    pub fn is_ultra_precision(&self) -> bool {
        self.ultra
    }
    pub fn set_digital_plus_steps(&mut self, steps: i32) {
        self.digital_plus_steps = steps.clamp(0, 4);
    }
    pub fn digital_plus_steps(&self) -> i32 {
        self.digital_plus_steps
    }

    fn run_stage(c: &[f64; 5], z: &mut [f64; 2], x: &mut [f64]) {
        let (b0, b1, b2, a1, a2) = (c[0], c[1], c[2], c[3], c[4]);
        let (mut lv1, mut lv2) = (z[0], z[1]);
        for v in x.iter_mut() {
            let input = *v;
            let output = input * b0 + lv1;
            *v = output;
            lv1 = input * b1 - output * a1 + lv2;
            lv2 = input * b2 - output * a2;
        }
        snap_to_zero(&mut lv1);
        snap_to_zero(&mut lv2);
        *z = [lv1, lv2];
    }

    /// Processes one lane in place.
    pub fn process_channel(&mut self, data: &mut [f32], lane: usize) {
        if data.is_empty() || !self.coefficients_ready {
            return;
        }
        let lane = lane.min(NUM_LANES - 1);
        if self.ultra {
            self.process_ultra(data, lane);
            return;
        }
        for chunk in data.chunks_mut(MAX_CHUNK) {
            let n = chunk.len();
            let work = &mut self.scratch[lane][..n];
            for (w, s) in work.iter_mut().zip(chunk.iter()) {
                *w = *s as f64;
            }
            for s in 0..self.active_stage_count {
                Self::run_stage(&self.coeffs[s], &mut self.biquad_state[lane][s], work);
            }
            for (s, w) in chunk.iter_mut().zip(work.iter()) {
                *s = *w as f32;
            }
        }
    }

    /// Two lanes in one pass, each with exactly process_channel's arithmetic.
    pub fn process_channel_pair(&mut self, a: &mut [f32], b: &mut [f32], lane_a: usize, lane_b: usize) {
        let n = a.len().min(b.len());
        let (a, b) = (&mut a[..n], &mut b[..n]);
        self.process_channel(a, lane_a);
        self.process_channel(b, lane_b);
    }

    /// Bands in series on lanes 0 and 1: the result of process_channel_pair on each band in turn
    /// (the JUCE build's wavefront layout computes the same numbers).
    pub fn process_cascade_pair(chain: &mut [&mut EqBand], a: &mut [f32], b: &mut [f32]) {
        for band in chain.iter_mut() {
            band.process_channel_pair(a, b, 0, 1);
        }
    }

    pub fn can_cascade(&self) -> bool {
        self.coefficients_ready && !self.ultra
    }

    fn process_ultra(&mut self, data: &mut [f32], lane: usize) {
        let z = &mut self.dd_state[lane];
        for v in data.iter_mut() {
            let mut x = Dd { hi: *v as f64, lo: 0.0 };
            for s in 0..self.active_stage_count {
                let c = &self.dd_coefficients[s];
                let st = &mut z[s];
                let y = dd_add(dd_scale(x, c[0]), st.z1);
                st.z1 = dd_add(dd_add(dd_scale(x, c[1]), dd_scale(y, -c[3])), st.z2);
                st.z2 = dd_add(dd_scale(x, c[2]), dd_scale(y, -c[4]));
                x = y;
            }
            *v = (x.hi + x.lo) as f32;
        }
    }

    pub fn magnitude_for_frequency(&self, freq: f64) -> f32 {
        if !self.active || !self.coefficients_ready || self.sample_rate <= 0.0 {
            return 1.0;
        }
        let mut mag = 1.0;
        for s in 0..self.active_stage_count {
            let c = &self.coeffs[s];
            let st = NormalizedStage { order: 2, c: [c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32, c[4] as f32] };
            mag *= rm::stage_magnitude(&st, freq, self.sample_rate);
        }
        mag as f32
    }

    pub fn export_stages(&self, dest: &mut [NormalizedStage; MAX_STAGES]) -> usize {
        let count = if self.coefficients_ready { self.active_stage_count } else { 0 };
        for (i, d) in dest.iter_mut().enumerate().take(count) {
            let c = &self.coeffs[i];
            *d = NormalizedStage { order: 2, c: [c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32, c[4] as f32] };
        }
        count
    }

    pub fn is_active(&self) -> bool {
        self.active
    }
    pub fn ty(&self) -> FilterType {
        self.applied_type
    }
    pub fn frequency(&self) -> f32 {
        self.applied_frequency
    }
    pub fn gain(&self) -> f32 {
        self.applied_gain
    }
    pub fn q(&self) -> f32 {
        self.applied_q
    }
    pub fn slope_db(&self) -> i32 {
        self.applied_slope
    }
    pub fn stereo_mode(&self) -> StereoMode {
        self.stereo_mode
    }
}
