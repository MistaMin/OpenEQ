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

/// One band's detector inputs for a control interval, as `advance` takes them.
#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    pub left: &'a [f32],
    pub right: &'a [f32],
    pub mix: Mix,
    pub rel_left: Option<&'a [f32]>,
    pub rel_right: Option<&'a [f32]>,
    pub rel_mix: Mix,
}

/// Writes `lane` of channels `P` and `P + 1` of a run of lane-major samples with the channels a
/// bank of `mix` filters: both for Energy, else the mixed one in `P` (`P + 1` stays silent).
fn fill_lane<const P: usize>(out: &mut [[[f32; 4]; 4]], lane: usize, mix: Mix, l: &[f32], r: &[f32]) {
    let rows = out.iter_mut().zip(l).zip(r);
    match mix {
        Mix::Energy => rows.for_each(|((o, &l), &r)| (o[P][lane], o[P + 1][lane]) = (l, r)),
        Mix::Left => rows.for_each(|((o, &l), _)| o[P][lane] = l),
        Mix::Right => rows.for_each(|((o, _), &r)| o[P][lane] = r),
        Mix::Mid => rows.for_each(|((o, &l), &r)| o[P][lane] = 0.5 * (l + r)),
        Mix::Side => rows.for_each(|((o, &l), &r)| o[P][lane] = 0.5 * (l - r)),
    }
}

/// One detector filter of four bands, a band per lane.
#[derive(Clone, Copy, Default)]
struct LaneBiquad {
    c: [[f32; 4]; 5],
    s1: [f32; 4],
    s2: [f32; 4],
}

impl LaneBiquad {
    fn load(&mut self, lane: usize, f: &FloatBiquad) {
        for (c, x) in self.c.iter_mut().zip(f.c) {
            c[lane] = x;
        }
        (self.s1[lane], self.s2[lane]) = (f.s1, f.s2);
    }
    fn store(&self, lane: usize, f: &mut FloatBiquad) {
        (f.s1, f.s2) = (self.s1[lane], self.s2[lane]);
    }
    /// `FloatBiquad::tick` in every lane.
    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    #[inline(always)]
    fn tick(&mut self, x: [f32; 4]) -> [f32; 4] {
        let [b0, b1, b2, a1, a2] = self.c;
        std::array::from_fn(|l| {
            let out = x[l] * b0[l] + self.s1[l];
            self.s1[l] = x[l] * b1[l] - out * a1[l] + self.s2[l];
            self.s2[l] = x[l] * b2[l] - out * a2[l];
            out
        })
    }
}

/// The detector loop of `advance` for four bands, a band per lane, so their recurrences share
/// vector instructions. Every lane runs every filter; a band keeps only what its loop would run.
#[derive(Default)]
struct LaneDetector {
    trigger: [LaneBiquad; 2],
    relative: [LaneBiquad; 2],
    envelope: [f32; 4],
    fast_envelope: [f32; 4],
    reference: [f32; 4],
    attack: [f32; 4],
    release: [f32; 4],
    fast_attack: [f32; 4],
    reference_coeff: [f32; 4],
    /// All ones in the lanes whose trigger mix is Energy, that filter the reference, whose
    /// reference mix is Energy.
    energy: [u32; 4],
    rel_band: [u32; 4],
    rel_energy: [u32; 4],
}

/// `if mask { a } else { b }` in each lane, bit for bit.
#[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
#[inline(always)]
fn select(mask: [u32; 4], a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|l| f32::from_bits((a[l].to_bits() & mask[l]) | (b[l].to_bits() & !mask[l])))
}

/// The level of a mix from its two channels (`fill_lane`): Energy's, or the first's magnitude.
#[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
#[inline(always)]
fn lane_level(energy: [u32; 4], a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    select(energy, std::array::from_fn(|l| (0.5 * (a[l] * a[l] + b[l] * b[l])).sqrt()), a.map(f32::abs))
}

/// One step of a follower in each lane: coefficient `rise` when the level is above it, else `fall`.
#[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
#[inline(always)]
fn follow(state: [f32; 4], level: [f32; 4], rise: [f32; 4], fall: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|l| {
        let c = if level[l] > state[l] { rise[l] } else { fall[l] };
        level[l] + c * (state[l] - level[l])
    })
}

#[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
impl LaneDetector {
    /// Each sample holds, lane-major, the trigger channels and the reference channels.
    fn run(&mut self, samples: &[[[f32; 4]; 4]]) {
        for x in samples {
            let level = lane_level(self.energy, self.trigger[0].tick(x[0]), self.trigger[1].tick(x[1]));
            self.envelope = follow(self.envelope, level, self.attack, self.release);
            self.fast_envelope = follow(self.fast_envelope, level, self.fast_attack, self.release);
            let (za, zb) = (self.relative[0].tick(x[2]), self.relative[1].tick(x[3]));
            let rlv = lane_level(self.rel_energy, select(self.rel_band, za, x[2]), select(self.rel_band, zb, x[3]));
            self.reference = follow(self.reference, rlv, self.reference_coeff, self.reference_coeff);
        }
    }
}

/// `LaneDetector::run` in NEON registers. Kept in arrays, the state's lanes compile to lane moves
/// and stack spills between samples, which made the loop half again as slow. Each instruction does
/// the scalar operation of `advance` in every lane, with the operands in the same order.
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
mod neon {
    use super::{LaneBiquad, LaneDetector};
    use std::arch::aarch64::{float32x4_t, uint32x4_t, vabsq_f32, vaddq_f32, vbslq_f32, vcgtq_f32, vdupq_n_f32, vld1q_f32, vld1q_u32, vmulq_f32, vsqrtq_f32, vst1q_f32, vsubq_f32};

    fn load(a: &[f32; 4]) -> float32x4_t {
        // SAFETY: reads the four floats of `a`; the build enables neon (this module's cfg).
        unsafe { vld1q_f32(a.as_ptr()) }
    }

    fn load_mask(a: &[u32; 4]) -> uint32x4_t {
        // SAFETY: reads the four words of `a`; the build enables neon.
        unsafe { vld1q_u32(a.as_ptr()) }
    }

    fn store(a: &mut [f32; 4], v: float32x4_t) {
        // SAFETY: writes the four floats of `a`; the build enables neon.
        unsafe { vst1q_f32(a.as_mut_ptr(), v) }
    }

    struct Biquad {
        c: [float32x4_t; 5],
        s1: float32x4_t,
        s2: float32x4_t,
    }

    impl Biquad {
        fn new(f: &LaneBiquad) -> Self {
            Self { c: f.c.each_ref().map(load), s1: load(&f.s1), s2: load(&f.s2) }
        }
        /// `FloatBiquad::tick` in every lane.
        #[target_feature(enable = "neon")]
        #[inline]
        fn tick(&mut self, x: float32x4_t) -> float32x4_t {
            let [b0, b1, b2, a1, a2] = self.c;
            let out = vaddq_f32(vmulq_f32(x, b0), self.s1);
            self.s1 = vaddq_f32(vsubq_f32(vmulq_f32(x, b1), vmulq_f32(out, a1)), self.s2);
            self.s2 = vsubq_f32(vmulq_f32(x, b2), vmulq_f32(out, a2));
            out
        }
    }

    /// The level of a mix from its two channels (`fill_lane`): Energy's, or the first's magnitude.
    #[target_feature(enable = "neon")]
    #[inline]
    fn level(energy: uint32x4_t, a: float32x4_t, b: float32x4_t) -> float32x4_t {
        let power = vmulq_f32(vdupq_n_f32(0.5), vaddq_f32(vmulq_f32(a, a), vmulq_f32(b, b)));
        vbslq_f32(energy, vsqrtq_f32(power), vabsq_f32(a))
    }

    /// One step of a follower in each lane: coefficient `rise` when the level is above it, else `fall`.
    #[target_feature(enable = "neon")]
    #[inline]
    fn follow(state: float32x4_t, level: float32x4_t, rise: float32x4_t, fall: float32x4_t) -> float32x4_t {
        let c = vbslq_f32(vcgtq_f32(level, state), rise, fall);
        vaddq_f32(level, vmulq_f32(c, vsubq_f32(state, level)))
    }

    #[target_feature(enable = "neon")]
    fn run_neon(d: &mut LaneDetector, samples: &[[[f32; 4]; 4]]) {
        let mut trigger = d.trigger.each_ref().map(Biquad::new);
        let mut relative = d.relative.each_ref().map(Biquad::new);
        let [mut envelope, mut fast_envelope, mut reference] = [&d.envelope, &d.fast_envelope, &d.reference].map(load);
        let [attack, release, fast_attack, reference_coeff] = [&d.attack, &d.release, &d.fast_attack, &d.reference_coeff].map(load);
        let [energy, rel_band, rel_energy] = [&d.energy, &d.rel_band, &d.rel_energy].map(load_mask);
        for x in samples {
            let [t0, t1, r0, r1] = x.each_ref().map(load);
            let lv = level(energy, trigger[0].tick(t0), trigger[1].tick(t1));
            envelope = follow(envelope, lv, attack, release);
            fast_envelope = follow(fast_envelope, lv, fast_attack, release);
            let (za, zb) = (relative[0].tick(r0), relative[1].tick(r1));
            let rlv = level(rel_energy, vbslq_f32(rel_band, za, r0), vbslq_f32(rel_band, zb, r1));
            // `advance`'s reference step: one coefficient either way.
            reference = vaddq_f32(rlv, vmulq_f32(reference_coeff, vsubq_f32(reference, rlv)));
        }
        for (b, f) in trigger.iter().chain(&relative).zip(d.trigger.iter_mut().chain(&mut d.relative)) {
            store(&mut f.s1, b.s1);
            store(&mut f.s2, b.s2);
        }
        store(&mut d.envelope, envelope);
        store(&mut d.fast_envelope, fast_envelope);
        store(&mut d.reference, reference);
    }

    impl LaneDetector {
        /// Each sample holds, lane-major, the trigger channels and the reference channels.
        pub(super) fn run(&mut self, samples: &[[[f32; 4]; 4]]) {
            // SAFETY: the build enables neon (this module's cfg), so the CPU running it has it.
            unsafe { run_neon(self, samples) }
        }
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

    /// The signal memory that `prepare` clears, without the coefficients. `Engine::reset` calls it:
    /// a host may activate an instance again without preparing it, and the envelopes must not carry on.
    pub fn reset(&mut self) {
        for f in self.filters.iter_mut().chain(self.relative_filters.iter_mut()) {
            f.reset();
        }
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

    /// Attack and release in ms, and the threshold before the automatic one.
    fn timing(s: &Settings) -> (f32, f32, f32) {
        if s.automatic { (8.0, 140.0, s.threshold_db) } else { (s.attack_ms, s.release_ms, s.threshold_db) }
    }

    /// Advances the envelope over the span and returns the gain offset at its end.
    #[allow(clippy::too_many_arguments)]
    pub fn advance(&mut self, left: Option<&[f32]>, right: Option<&[f32]>, num_samples: usize, detect_mix: Mix, rel_left: Option<&[f32]>, rel_right: Option<&[f32]>, rel_mix: Mix, s: &Settings) -> f32 {
        let (attack, release, mut threshold) = Self::timing(s);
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
        self.finish(threshold, s)
    }

    /// The end of `advance` after its detector loop: the gain offset from the envelopes.
    fn finish(&mut self, mut threshold: f32, s: &Settings) -> f32 {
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

    /// `advance` for up to four bands, `engines[i]` for each `(i, inputs, settings)`, writing each
    /// gain offset to `out`. The bands share the detector loop a band per vector lane, each lane
    /// doing its band's arithmetic in the same order, so every band gets the bits `advance` gives
    /// it. Bands the lanes cannot take (spans of unequal length) go through `advance` instead.
    pub fn advance_lanes(engines: &mut [DynamicsEngine], bands: &[(usize, Inputs<'_>, Settings)], out: &mut [f32]) {
        let n = bands.first().map_or(0, |b| b.1.left.len());
        let fits = |(i, x, _): &(usize, Inputs<'_>, Settings)| {
            let e = &engines[*i];
            let len_ok = |s: Option<&[f32]>| s.is_none_or(|s| s.len() == n);
            e.sample_rate > 0.0 && n <= e.capacity && x.left.len() == n && x.right.len() == n && len_ok(x.rel_left) && len_ok(x.rel_right)
        };
        if n == 0 || bands.len() > 4 || !bands.iter().all(fits) {
            for ((i, x, s), o) in bands.iter().zip(out) {
                *o = engines[*i].advance(Some(x.left), Some(x.right), x.left.len(), x.mix, x.rel_left, x.rel_right, x.rel_mix, s);
            }
            return;
        }
        let mut d = LaneDetector::default();
        let mut thresholds = [0.0; 4];
        for (l, (i, x, s)) in bands.iter().enumerate() {
            let e = &engines[*i];
            let (attack, release, threshold) = Self::timing(s);
            thresholds[l] = threshold;
            d.attack[l] = e.coeff_for_ms(attack);
            d.release[l] = e.coeff_for_ms(release);
            d.fast_attack[l] = e.coeff_for_ms(1.0);
            d.reference_coeff[l] = e.coeff_for_ms(80.0);
            for k in 0..2 {
                d.trigger[k].load(l, &e.filters[k]);
                d.relative[k].load(l, &e.relative_filters[k]);
            }
            (d.envelope[l], d.fast_envelope[l], d.reference[l]) = (e.envelope, e.fast_envelope, e.reference);
            let mask = |on: bool| if on { u32::MAX } else { 0 };
            (d.energy[l], d.rel_band[l], d.rel_energy[l]) = (mask(x.mix == Mix::Energy), mask(s.relative_free), mask(x.rel_mix == Mix::Energy));
        }
        let mut samples = [[[0.0f32; 4]; 4]; 64];
        for start in (0..n).step_by(samples.len()) {
            let len = (n - start).min(samples.len());
            let span = start..start + len;
            for (l, (_, x, _)) in bands.iter().enumerate() {
                let rl = x.rel_left.unwrap_or(x.left);
                let rr = x.rel_right.unwrap_or(if x.rel_left.is_some() { rl } else { x.right });
                fill_lane::<0>(&mut samples, l, x.mix, &x.left[span.clone()], &x.right[span.clone()]);
                fill_lane::<2>(&mut samples, l, x.rel_mix, &rl[span.clone()], &rr[span.clone()]);
            }
            d.run(&samples[..len]);
        }
        for (l, ((i, x, s), o)) in bands.iter().zip(out).enumerate() {
            let e = &mut engines[*i];
            d.trigger[0].store(l, &mut e.filters[0]);
            if x.mix == Mix::Energy {
                d.trigger[1].store(l, &mut e.filters[1]);
            }
            snap_bank(x.mix, &mut e.filters);
            if s.relative_free {
                d.relative[0].store(l, &mut e.relative_filters[0]);
                if x.rel_mix == Mix::Energy {
                    d.relative[1].store(l, &mut e.relative_filters[1]);
                }
                snap_bank(x.rel_mix, &mut e.relative_filters);
            }
            (e.envelope, e.fast_envelope, e.reference) = (d.envelope[l], d.fast_envelope[l], d.reference[l]);
            *o = e.finish(thresholds[l], s);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn state_bits(e: &DynamicsEngine) -> Vec<u32> {
        let filters = e.filters.iter().chain(&e.relative_filters).flat_map(|f| [f.s1, f.s2]);
        [e.envelope, e.fast_envelope, e.reference, e.gain_level, e.last_threshold_db].into_iter().chain(filters).map(f32::to_bits).collect()
    }

    /// `advance_lanes` gives every band the gain offset and the state `advance` gives it, bit for
    /// bit, across mixes, sidechains, relative bands, settings, levels and span lengths.
    #[test]
    fn lanes_match_advance_bit_for_bit() {
        let mut seed = 0x2545_f491_u32;
        let mut rand = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize
        };
        let mixes = [Mix::Energy, Mix::Left, Mix::Right, Mix::Mid, Mix::Side];
        let filters = [(80.0, 0.7), (1000.0, 3.0), (9000.0, 12.0)];
        for case in 0..60 {
            let count = 1 + case % 4;
            let setup: Vec<_> = (0..count)
                .map(|_| {
                    let s = Settings {
                        attack_ms: [0.0, 1.0, 15.0, 80.0][rand() % 4],
                        release_ms: [5.0, 150.0, 900.0][rand() % 3],
                        transient_percent: [0.0, 40.0, 100.0][rand() % 3],
                        automatic: rand() % 3 == 0,
                        relative_percent: [0.0, 50.0][rand() % 2],
                        relative_free: rand() % 2 == 0,
                        ..Settings::default()
                    };
                    (s, mixes[rand() % 5], mixes[rand() % 5], rand() % 3, filters[rand() % 3], filters[rand() % 3])
                })
                .collect();
            let engines = || -> Vec<DynamicsEngine> {
                let new = |&(_, _, _, _, (tf, tq), (rf, rq))| {
                    let mut e = DynamicsEngine::default();
                    e.prepare(48000.0, 128);
                    e.set_trigger_filter(tf, tq);
                    e.set_relative_filter(rf, rq);
                    e
                };
                setup.iter().map(new).collect()
            };
            let (mut lanes, mut single) = (engines(), engines());
            for n in [64, 17, 1, 100, 64, 3] {
                let gain = [0.0, 1.0e-6, 1.0e-3, 0.3, 10.0][rand() % 5];
                let signal: Vec<Vec<f32>> = (0..4 * count).map(|_| (0..n).map(|_| gain * (rand() as f32 / u32::MAX as f32 - 0.5)).collect()).collect();
                let bands: Vec<_> = setup
                    .iter()
                    .zip(signal.chunks(4))
                    .enumerate()
                    .map(|(k, (&(s, mix, rel_mix, sidechain, _, _), ch))| {
                        let (rel_left, rel_right) = match sidechain {
                            0 => (None, None),
                            1 => (Some(&ch[2][..]), Some(&ch[3][..])),
                            _ => (Some(&ch[2][..]), None),
                        };
                        (k, Inputs { left: &ch[0], right: &ch[1], mix, rel_left, rel_right, rel_mix }, s)
                    })
                    .collect();
                let mut out = [0.0; 4];
                DynamicsEngine::advance_lanes(&mut lanes, &bands, &mut out);
                for ((k, x, s), o) in bands.iter().zip(out) {
                    let want = single[*k].advance(Some(x.left), Some(x.right), n, x.mix, x.rel_left, x.rel_right, x.rel_mix, s);
                    assert_eq!(o.to_bits(), want.to_bits(), "case {case}, span {n}, band {k}");
                    assert_eq!(state_bits(&lanes[*k]), state_bits(&single[*k]), "case {case}, span {n}, band {k}");
                }
            }
        }
    }
}
