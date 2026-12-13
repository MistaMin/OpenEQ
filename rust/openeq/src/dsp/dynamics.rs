//! Sample-rate dynamic gain (port of Source/DynamicsEngine.h).

/// juce::Decibels::gainToDecibels with a floor.
#[inline]
pub fn gain_to_db(g: f32, floor: f32) -> f32 {
    if g > 0.0 {
        (20.0 * g.log10()).max(floor)
    } else {
        floor
    }
}

/// juce::dsp::IIR::Filter<float> for one biquad: transposed direct form II, state snapped to zero
/// at the end of each block.
#[derive(Clone, Copy, Default)]
pub struct FloatBiquad {
    pub c: [f32; 5],
    s1: f32,
    s2: f32,
}

impl FloatBiquad {
    pub fn set_raw(&mut self, raw: &[f64; 6]) {
        let a0 = raw[3] as f32;
        let inv = if a0 != 0.0 { 1.0 / a0 } else { 0.0 };
        self.c = [raw[0] as f32 * inv, raw[1] as f32 * inv, raw[2] as f32 * inv, raw[4] as f32 * inv, raw[5] as f32 * inv];
    }
    pub fn reset(&mut self) {
        self.s1 = 0.0;
        self.s2 = 0.0;
    }
    /// The end of a block: state this small snaps to zero.
    fn snap(&mut self) {
        if !(self.s1 < -1.0e-8 || self.s1 > 1.0e-8) {
            self.s1 = 0.0;
        }
        if !(self.s2 < -1.0e-8 || self.s2 > 1.0e-8) {
            self.s2 = 0.0;
        }
    }
    #[inline]
    pub fn tick(&mut self, input: f32) -> f32 {
        let [b0, b1, b2, a1, a2] = self.c;
        let out = input * b0 + self.s1;
        self.s1 = input * b1 - out * a1 + self.s2;
        self.s2 = input * b2 - out * a2;
        out
    }
}

/// juce ArrayCoefficients<float>::makeBandPass, computed in float as the JUCE build did.
pub fn band_pass_f32(sr: f64, f: f32, q: f32) -> [f64; 6] {
    let n = 1.0 / (std::f32::consts::PI * f / sr as f32).tan();
    let n2 = n * n;
    let iq = 1.0 / q;
    let c1 = 1.0 / (1.0 + iq * n + n2);
    [(c1 * n * iq) as f64, 0.0, (-c1 * n * iq) as f64, 1.0, (c1 * 2.0 * (1.0 - n2)) as f64, (c1 * (1.0 - iq * n + n2)) as f64]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mix {
    #[default]
    Energy = 0,
    Left,
    Right,
    Mid,
    Side,
}

impl Mix {
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Self::Left,
            2 => Self::Right,
            3 => Self::Mid,
            4 => Self::Side,
            _ => Self::Energy,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub threshold_db: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub transient_percent: f32,
    pub automatic: bool,
    pub relative_percent: f32,
    pub relative_free: bool,
    pub modern: bool,
    pub below_on: bool,
    pub below_range_db: f32,
    pub below_ratio: f32,
    pub above_on: bool,
    pub above_range_db: f32,
    pub above_ratio: f32,
    pub action: i32,
    pub range_db: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            threshold_db: -24.0,
            knee_db: 0.0,
            attack_ms: 15.0,
            release_ms: 150.0,
            transient_percent: 0.0,
            automatic: false,
            relative_percent: 0.0,
            relative_free: false,
            modern: false,
            below_on: false,
            below_range_db: 6.0,
            below_ratio: 1.0,
            above_on: false,
            above_range_db: -6.0,
            above_ratio: 1.0,
            action: 0,
            range_db: 6.0,
        }
    }
}

pub struct DynamicsEngine {
    sample_rate: f64,
    envelope: f32,
    fast_envelope: f32,
    gain_level: f32,
    last_threshold_db: f32,
    reference: f32,
    last_frequency: f32,
    last_q: f32,
    trigger_ready: bool,
    last_rel_frequency: f32,
    last_rel_q: f32,
    relative_ready: bool,
    filters: [FloatBiquad; 2],
    relative_filters: [FloatBiquad; 2],
    /// The most samples one call reads (0 before prepare).
    capacity: usize,
}

impl Default for DynamicsEngine {
    fn default() -> Self {
        Self {
            sample_rate: 44100.0,
            envelope: 0.0,
            fast_envelope: 0.0,
            gain_level: 0.0,
            last_threshold_db: -24.0,
            reference: 0.0,
            last_frequency: -1.0,
            last_q: -1.0,
            trigger_ready: false,
            last_rel_frequency: -1.0,
            last_rel_q: -1.0,
            relative_ready: false,
            filters: [FloatBiquad::default(); 2],
            relative_filters: [FloatBiquad::default(); 2],
            capacity: 0,
        }
    }
}

/// One sample through a detector bank: the mix, filtered (both channels for Energy), and its level.
#[inline(always)]
fn filtered_level(mix: Mix, bank: &mut [FloatBiquad; 2], l: f32, r: f32) -> f32 {
    match mix {
        Mix::Energy => {
            let a = bank[0].tick(l);
            let b = bank[1].tick(r);
            (0.5 * (a * a + b * b)).sqrt()
        }
        Mix::Left => bank[0].tick(l).abs(),
        Mix::Right => bank[0].tick(r).abs(),
        Mix::Mid => bank[0].tick(0.5 * (l + r)).abs(),
        Mix::Side => bank[0].tick(0.5 * (l - r)).abs(),
    }
}

/// The end of a block for the filters `filtered_level` ran.
fn snap_bank(mix: Mix, bank: &mut [FloatBiquad; 2]) {
    bank[0].snap();
    if mix == Mix::Energy {
        bank[1].snap();
    }
}

fn broadband_level(mix: Mix, l: f32, r: f32) -> f32 {
    match mix {
        Mix::Left => l.abs(),
        Mix::Right => r.abs(),
        Mix::Mid => (0.5 * (l + r)).abs(),
        Mix::Side => (0.5 * (l - r)).abs(),
        Mix::Energy => (0.5 * (l * l + r * r)).sqrt(),
    }
}

fn limited_offset(depth_db: f32, range_db: f32) -> f32 {
    let m = depth_db.max(0.0).min(range_db.abs());
    if range_db < 0.0 {
        -m
    } else {
        m
    }
}

fn soft_knee(region: f32, knee_db: f32) -> f32 {
    let knee = knee_db.max(0.0);
    if knee <= 0.05 {
        return region.max(0.0);
    }
    let half = 0.5 * knee;
    if region <= -half {
        return 0.0;
    }
    if region >= half {
        return region;
    }
    let t = (region + half) / knee;
    t * t * half
}

impl DynamicsEngine {
    pub fn prepare(&mut self, sample_rate: f64, max_block: usize) {
        self.sample_rate = sample_rate;
        self.capacity = max_block.max(1);
        let c = band_pass_f32(sample_rate, 1000.0, 0.7);
        for f in self.filters.iter_mut().chain(self.relative_filters.iter_mut()) {
            f.set_raw(&c);
            f.reset();
        }
        self.last_frequency = 1000.0;
        self.last_q = 0.7;
        self.trigger_ready = true;
        self.last_rel_frequency = 1000.0;
        self.last_rel_q = 0.7;
        self.relative_ready = true;
        self.envelope = 0.0;
        self.fast_envelope = 0.0;
        self.gain_level = 0.0;
        self.reference = 0.0;
    }

    fn set_band_pass(bank: &mut [FloatBiquad; 2], sr: f64, stored_f: &mut f32, stored_q: &mut f32, ready: &mut bool, freq: f64, q: f64) {
        if sr <= 0.0 {
            return;
        }
        let f = freq as f32;
        let qv = q as f32;
        if *ready && f.to_bits() == stored_f.to_bits() && qv.to_bits() == stored_q.to_bits() {
            return;
        }
        let c = band_pass_f32(sr, f, qv);
        for flt in bank.iter_mut() {
            flt.set_raw(&c);
            flt.reset();
        }
        *stored_f = f;
        *stored_q = qv;
        *ready = true;
    }

    pub fn set_trigger_filter(&mut self, freq: f64, q: f64) {
        Self::set_band_pass(&mut self.filters, self.sample_rate, &mut self.last_frequency, &mut self.last_q, &mut self.trigger_ready, freq, q);
    }

    pub fn set_relative_filter(&mut self, freq: f64, q: f64) {
        Self::set_band_pass(&mut self.relative_filters, self.sample_rate, &mut self.last_rel_frequency, &mut self.last_rel_q, &mut self.relative_ready, freq, q);
    }

    fn coeff_for_ms(&self, ms: f32) -> f32 {
        let samples = (self.sample_rate as f32 * ms.max(0.05) / 1000.0).max(1.0);
        (-1.0 / samples).exp()
    }

    /// Advances the envelope over the span and returns the gain offset at its end.
    #[allow(clippy::too_many_arguments)]
    pub fn advance(&mut self, left: Option<&[f32]>, right: Option<&[f32]>, num_samples: usize, detect_mix: Mix, rel_left: Option<&[f32]>, rel_right: Option<&[f32]>, rel_mix: Mix, s: &Settings) -> f32 {
        let (mut attack, mut release, mut threshold) = (s.attack_ms, s.release_ms, s.threshold_db);
        if s.automatic {
            attack = 8.0;
            release = 140.0;
        }
        let cap = self.capacity;
        let left = match left {
            Some(l) if num_samples > 0 && self.sample_rate > 0.0 && cap > 0 => l,
            _ => {
                self.gain_level = self.envelope;
                if s.automatic {
                    threshold = (self.reference_db() + 8.0).clamp(-60.0, 0.0);
                }
                self.last_threshold_db = threshold;
                return self.gain_for(threshold, s);
            }
        };
        let n = num_samples.min(cap).min(left.len());
        let det_right = right.unwrap_or(left);
        let n = n.min(det_right.len());
        let rl = rel_left.unwrap_or(left);
        let rr = rel_right.unwrap_or(if rel_left.is_some() { rl } else { det_right });
        let m = n.min(rl.len()).min(rr.len());
        let use_band = s.relative_free;

        let ac = self.coeff_for_ms(attack);
        let rc = self.coeff_for_ms(release);
        let fac = self.coeff_for_ms(1.0);
        let refc = self.coeff_for_ms(80.0);
        // One pass over filters, envelopes and reference, so their recurrences overlap; each keeps
        // its own arithmetic. The trigger bank alone runs on to its inputs' end (n >= m).
        let mut bank = self.filters;
        let mut rel_bank = self.relative_filters;
        let (mut envelope, mut fast_envelope, mut reference) = (self.envelope, self.fast_envelope, self.reference);
        for i in 0..m {
            let level = filtered_level(detect_mix, &mut bank, left[i], det_right[i]);
            let follow = if level > envelope { ac } else { rc };
            envelope = level + follow * (envelope - level);
            let ff = if level > fast_envelope { fac } else { rc };
            fast_envelope = level + ff * (fast_envelope - level);
            let rlv = if use_band { filtered_level(rel_mix, &mut rel_bank, rl[i], rr[i]) } else { broadband_level(rel_mix, rl[i], rr[i]) };
            reference = rlv + refc * (reference - rlv);
        }
        for i in m..n {
            filtered_level(detect_mix, &mut bank, left[i], det_right[i]);
        }
        snap_bank(detect_mix, &mut bank);
        if use_band {
            snap_bank(rel_mix, &mut rel_bank);
        }
        self.filters = bank;
        self.relative_filters = rel_bank;
        (self.envelope, self.fast_envelope, self.reference) = (envelope, fast_envelope, reference);
        self.gain_level = self.envelope;
        if s.transient_percent > 0.05 {
            let blend = (s.transient_percent / 100.0).clamp(0.0, 1.0);
            self.gain_level = (self.envelope + blend * (self.fast_envelope - self.envelope)).max(0.0);
        }
        if s.automatic {
            threshold = (self.reference_db() + 8.0).clamp(-60.0, 0.0);
        }
        self.last_threshold_db = threshold;
        self.gain_for(threshold, s)
    }

    pub fn envelope_db(&self) -> f32 {
        gain_to_db(self.envelope, -100.0)
    }
    pub fn last_threshold_db(&self) -> f32 {
        self.last_threshold_db
    }
    pub fn reference_db(&self) -> f32 {
        gain_to_db(self.reference, -100.0).max(-80.0)
    }

    fn gain_for(&self, threshold: f32, s: &Settings) -> f32 {
        let band_db = gain_to_db(self.gain_level, -100.0);
        let raw_ref = gain_to_db(self.reference, -100.0);
        if raw_ref < -70.0 && band_db < -70.0 {
            return 0.0;
        }
        let blend = (s.relative_percent / 100.0).clamp(0.0, 1.0);
        let relative_db = band_db - self.reference_db();
        let used = band_db + blend * (relative_db - band_db);
        if s.modern {
            let signed = soft_knee(used - threshold, s.knee_db) - soft_knee(threshold - used, s.knee_db);
            if signed > 0.0 {
                return if s.above_on { limited_offset(signed * s.above_ratio, s.above_range_db) } else { 0.0 };
            }
            if signed < 0.0 {
                return if s.below_on { limited_offset(-signed * s.below_ratio, s.below_range_db) } else { 0.0 };
            }
            return 0.0;
        }
        let region = if s.action == 0 { used - threshold } else { threshold - used };
        let depth = soft_knee(region, s.knee_db);
        if depth <= 0.0 {
            return 0.0;
        }
        if s.range_db >= 0.0 {
            depth.min(s.range_db)
        } else {
            (-depth).max(s.range_db)
        }
    }
}
