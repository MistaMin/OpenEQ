//! Audio-thread filter state for one band (port of Source/EQBand.h).
//! The biquad cascade runs in double; samples enter and leave as f32. Allocation-free.

use super::response_model::{self as rm, FilterType, NormalizedStage, StereoMode, MAX_STAGES};

pub const NUM_LANES: usize = 4; // 0/1 = left/mid, right/side; 2/3 = the split second path
pub const MAX_CHUNK: usize = 512;
/// A chain call cuts each chunk into this many sub-blocks; that many bands run interleaved.
const SUB_BLOCKS: usize = 4;
/// Bands in one chain pass; a longer chain runs as consecutive passes.
const MAX_LINKS: usize = 32;
/// Stages one kernel call interleaves at most; a diagonal step with more runs them in even groups.
const GROUP: usize = 8;
/// Jobs of one diagonal step: every stage of every live band, a vector for each of two chains.
const MAX_JOBS: usize = 2 * SUB_BLOCKS * MAX_STAGES;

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

/// A stage's coefficients b0 b1 b2 a1 a2 for the two lanes of a vector.
type LaneCoeffs = [[f64; 2]; 5];

/// One band of a chain call (`EqBand::process_chain`).
#[derive(Clone, Copy, Debug)]
pub struct Link {
    pub band: usize,
    /// Where the band works: Stereo and MidSide run lanes 0 and 1, the others one lane.
    /// A mono chain treats every band as Left.
    pub mode: StereoMode,
    /// Per processed lane: None when the filtered signal replaces the input, else the wet
    /// amount at the start and at the end of the call (process_lane's ramp).
    pub ramp: [Option<(f32, f32)>; 2],
}

/// One chain of `EqBand::process_chains`: its bands, the links to run in order, its channels.
pub struct ChainIo<'a> {
    pub bands: &'a mut [EqBand],
    pub links: &'a [Link],
    pub left: &'a mut [f32],
    /// None: mono, every band on lane 0 of `left`.
    pub right: Option<&'a mut [f32]>,
}

pub struct EqBand {
    ultra: bool,
    dd_coefficients: [[f64; 5]; MAX_STAGES],
    dd_state: [[DdState; NUM_LANES]; MAX_STAGES],
    /// Installed, normalised coefficients b0 b1 b2 a1 a2.
    coeffs: [[f64; 5]; MAX_STAGES],
    biquad_state: [[[f64; 2]; NUM_LANES]; MAX_STAGES],
    /// A chain call's samples in flight through this band (lanes a and b; in ultra, hi then lo).
    scratch: [[f64; 2]; 2 * MAX_CHUNK],
    /// `coeffs` in both lanes of a vector, kept with them.
    lane_coeffs: [LaneCoeffs; MAX_STAGES],
    /// A chain call's coefficients of a band paired with the other chain's (see `Slot::paired`).
    pair_coeffs: [LaneCoeffs; MAX_STAGES],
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
    digital_plus: rm::DigitalPlusGrid,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            ultra: false,
            dd_coefficients: [[0.0; 5]; MAX_STAGES],
            dd_state: [[DdState::default(); NUM_LANES]; MAX_STAGES],
            coeffs: [[1.0, 0.0, 0.0, 0.0, 0.0]; MAX_STAGES],
            biquad_state: [[[0.0; 2]; NUM_LANES]; MAX_STAGES],
            scratch: [[0.0; 2]; 2 * MAX_CHUNK],
            lane_coeffs: [[[0.0; 2]; 5]; MAX_STAGES],
            pair_coeffs: [[[0.0; 2]; 5]; MAX_STAGES],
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
            digital_plus: rm::DigitalPlusGrid::default(),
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
        self.biquad_state = [[[0.0; 2]; NUM_LANES]; MAX_STAGES];
        self.dd_state = [[DdState::default(); NUM_LANES]; MAX_STAGES];
    }

    /// Installs this design. Returns false when it matches what is installed already.
    pub fn apply_if_changed(&mut self, ty: FilterType, frequency: f32, gain_db: f32, q: f32, slope_db: i32) -> bool {
        self.apply_design(None, ty, frequency, gain_db, q, slope_db)
    }

    /// `apply_if_changed`, taking the stages from `twin` when it holds the design these inputs make
    /// (a split's tail band beside its main band at equal split gains): designed once, not twice.
    pub fn apply_like(&mut self, twin: &EqBand, ty: FilterType, frequency: f32, gain_db: f32, q: f32, slope_db: i32) -> bool {
        self.apply_design(Some(twin), ty, frequency, gain_db, q, slope_db)
    }

    fn apply_design(&mut self, twin: Option<&EqBand>, ty: FilterType, frequency: f32, gain_db: f32, q: f32, slope_db: i32) -> bool {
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
        // The design is a function of the key alone, so a twin holding this key has these stages.
        let (to_write, applied_frequency, applied_q) = match twin.filter(|t| t.coefficients_ready && t.design_key == Some(key)) {
            Some(t) => {
                let n = t.active_stage_count;
                self.coeffs[..n].copy_from_slice(&t.coeffs[..n]);
                self.dd_coefficients[..n].copy_from_slice(&t.dd_coefficients[..n]);
                self.lane_coeffs[..n].copy_from_slice(&t.lane_coeffs[..n]);
                (n, t.applied_frequency, t.applied_q)
            }
            None => {
                let mut designed = rm::design_band_t(ty, frequency, gain_db, q, slope_db, self.sample_rate);
                let mut to_write = designed.stage_count.clamp(1, MAX_STAGES);

                if self.digital_plus_steps > 0 && to_write < MAX_STAGES {
                    let mut i = 0;
                    while i < designed.stage_count && to_write < MAX_STAGES {
                        let mut all_passes = [(0.0, 0.0); MAX_STAGES];
                        let steps = (self.digital_plus_steps as usize).min(MAX_STAGES - to_write);
                        self.digital_plus.all_passes(&designed.raw[i], designed.frequency, self.sample_rate, &mut all_passes[..steps]);
                        for &(d1, d2) in &all_passes[..steps] {
                            designed.raw[to_write] = [d2, d1, 1.0, 1.0, d1, d2];
                            to_write += 1;
                        }
                        i += 1;
                    }
                }
                for i in 0..to_write {
                    let n = normalise(&designed.raw[i]);
                    self.coeffs[i] = n;
                    self.dd_coefficients[i] = n;
                    self.lane_coeffs[i] = n.map(|v| [v; 2]);
                }
                (to_write, designed.frequency, designed.q)
            }
        };

        let topology_changed = !self.coefficients_ready
            || ty != self.applied_type
            || to_write != self.active_stage_count
            || (rm::is_cut(ty) && slope_db != self.applied_slope);

        self.active_stage_count = to_write;
        self.applied_type = ty;
        self.applied_slope = slope_db;
        self.applied_frequency = applied_frequency;
        self.applied_gain = gain_db;
        self.applied_q = applied_q;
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
        let steps = steps.clamp(0, 4);
        if steps != self.digital_plus_steps {
            self.digital_plus_steps = steps;
            // `apply_if_changed` returns early for unchanged frequency, gain, Q and type, and does
            // not look at the steps: forget the design so the next one carries the new stages.
            self.coefficients_ready = false;
        }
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
        let scratch = self.scratch.as_flattened_mut();
        for chunk in data.chunks_mut(MAX_CHUNK) {
            let n = chunk.len();
            let work = &mut scratch[..n];
            for (w, s) in work.iter_mut().zip(chunk.iter()) {
                *w = *s as f64;
            }
            for s in 0..self.active_stage_count {
                Self::run_stage(&self.coeffs[s], &mut self.biquad_state[s][lane], work);
            }
            for (s, w) in chunk.iter_mut().zip(work.iter()) {
                *s = *w as f32;
            }
        }
    }

    /// Runs `links` in series over the channels (`right` None: mono, every band on lane 0 of
    /// `left`), bit for bit what running each band over the whole call in turn gives: per lane
    /// process_channel, the wet ramp, the mid/side encode and decode, f32 between bands.
    ///
    /// Each stage is a recurrence whose ~13-cycle step leaves the FP units mostly idle, so a
    /// chunk is cut into sub-blocks and the chain's bands run on a diagonal: band j works on
    /// sub-block u at step u + j. The stages of a step run interleaved, a band's next stage one
    /// sample behind the one before it; every stage still sees its samples in order and snaps at
    /// the chunk's end.
    pub fn process_chain(bands: &mut [EqBand], links: &[Link], left: &mut [f32], right: Option<&mut [f32]>) {
        Self::process_chains([Some(ChainIo { bands, links, left, right }), None]);
    }

    /// `process_chain` on each chain. Two chains of one length whose links name the same bands
    /// run side by side, bit for bit as one after the other: their stages share the diagonal,
    /// and a one-lane band with as many stages in both runs as one vector, a chain per lane.
    pub fn process_chains(chains: [Option<ChainIo<'_>>; 2]) {
        match chains {
            [Some(a), Some(b)] if side_by_side(&a, &b) => run_chains(a, Some(b)),
            [a, b] => {
                for c in [a, b].into_iter().flatten() {
                    run_chains(c, None);
                }
            }
        }
    }

    fn process_ultra(&mut self, data: &mut [f32], lane: usize) {
        for v in data.iter_mut() {
            let mut x = Dd { hi: *v as f64, lo: 0.0 };
            for s in 0..self.active_stage_count {
                let c = &self.dd_coefficients[s];
                let st = &mut self.dd_state[s][lane];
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

/// A stage's arithmetic in a chain pass, on lanes a and b of a vector, each lane with its own
/// coefficients: every lane gets exactly the one-lane code's operations in its order. A one-lane
/// band alone runs its lane in both; the copy computes the same bits.
trait Kernel {
    /// One sample of lanes a and b between stages.
    type X: Copy + Default;
    /// A stage's running state on lanes a and b.
    type V: Copy;
    /// One lane's stored state.
    type Z: Copy;
    #[allow(clippy::type_complexity)]
    fn parts(band: &mut EqBand) -> (&mut [Self::X], &mut [[Self::Z; NUM_LANES]; MAX_STAGES], &[[f64; 5]; MAX_STAGES]);
    fn input(a: f32, b: f32) -> Self::X;
    /// Lane `lane` of a sample, from one value.
    fn set(x: &mut Self::X, lane: usize, v: f32);
    fn output(x: Self::X) -> [f32; 2];
    /// Lane `L` of `output`.
    fn lane<const L: usize>(x: Self::X) -> f32;
    fn load(a: Self::Z, b: Self::Z) -> Self::V;
    fn store(v: Self::V) -> [Self::Z; 2];
    fn step(x: Self::X, c: &LaneCoeffs, v: &mut Self::V) -> Self::X;
    /// The state at the end of a chunk.
    fn finish(z: &mut Self::Z);
    /// A +0 state, which an identity stage keeps +0 (see `plain`).
    fn at_rest(z: &Self::Z) -> bool;
}

/// run_stage on two lanes.
struct Biquad;

impl Kernel for Biquad {
    type X = [f64; 2];
    type V = [[f64; 2]; 2];
    type Z = [f64; 2];
    fn parts(band: &mut EqBand) -> (&mut [[f64; 2]], &mut [[[f64; 2]; NUM_LANES]; MAX_STAGES], &[[f64; 5]; MAX_STAGES]) {
        (&mut band.scratch, &mut band.biquad_state, &band.coeffs)
    }
    fn input(a: f32, b: f32) -> [f64; 2] {
        [a as f64, b as f64]
    }
    fn set(x: &mut [f64; 2], lane: usize, v: f32) {
        x[lane & 1] = v as f64;
    }
    fn output(x: [f64; 2]) -> [f32; 2] {
        [x[0] as f32, x[1] as f32]
    }
    fn lane<const L: usize>(x: [f64; 2]) -> f32 {
        x[L & 1] as f32
    }
    fn load(a: [f64; 2], b: [f64; 2]) -> [[f64; 2]; 2] {
        [[a[0], b[0]], [a[1], b[1]]]
    }
    fn store(v: [[f64; 2]; 2]) -> [[f64; 2]; 2] {
        [[v[0][0], v[1][0]], [v[0][1], v[1][1]]]
    }
    #[inline(always)]
    fn step(x: [f64; 2], c: &LaneCoeffs, v: &mut [[f64; 2]; 2]) -> [f64; 2] {
        // The same operations per lane as below, kept in vector registers (separate multiply
        // and add: no fusing).
        #[cfg(target_arch = "aarch64")]
        // SAFETY: NEON is part of every aarch64 target; the loads and stores are of whole arrays.
        unsafe {
            use std::arch::aarch64::*;
            let ld = |p: &[f64; 2]| vld1q_f64(p.as_ptr());
            let (xv, z1, z2) = (ld(&x), ld(&v[0]), ld(&v[1]));
            let out = vaddq_f64(vmulq_f64(xv, ld(&c[0])), z1);
            vst1q_f64(v[0].as_mut_ptr(), vaddq_f64(vsubq_f64(vmulq_f64(xv, ld(&c[1])), vmulq_f64(out, ld(&c[3]))), z2));
            vst1q_f64(v[1].as_mut_ptr(), vsubq_f64(vmulq_f64(xv, ld(&c[2])), vmulq_f64(out, ld(&c[4]))));
            let mut y = [0.0; 2];
            vst1q_f64(y.as_mut_ptr(), out);
            y
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            let [b0, b1, b2, a1, a2] = *c;
            let [z1, z2] = *v;
            let out = [x[0] * b0[0] + z1[0], x[1] * b0[1] + z1[1]];
            *v = [[x[0] * b1[0] - out[0] * a1[0] + z2[0], x[1] * b1[1] - out[1] * a1[1] + z2[1]], [x[0] * b2[0] - out[0] * a2[0], x[1] * b2[1] - out[1] * a2[1]]];
            out
        }
    }
    fn finish(z: &mut [f64; 2]) {
        snap_to_zero(&mut z[0]);
        snap_to_zero(&mut z[1]);
    }
    fn at_rest(z: &[f64; 2]) -> bool {
        z[0].to_bits() == 0 && z[1].to_bits() == 0
    }
}

type Pair = [f64; 2];

#[inline(always)]
fn add2(a: Pair, b: Pair) -> Pair {
    [a[0] + b[0], a[1] + b[1]]
}
#[inline(always)]
fn sub2(a: Pair, b: Pair) -> Pair {
    [a[0] - b[0], a[1] - b[1]]
}
/// quick_two_sum, two_sum, dd_add and dd_scale on two lanes; a double-double is [hi, lo].
#[inline(always)]
fn quick_two_sum2(a: Pair, b: Pair) -> [Pair; 2] {
    let s = add2(a, b);
    [s, sub2(b, sub2(s, a))]
}
#[inline(always)]
fn two_sum2(a: Pair, b: Pair) -> [Pair; 2] {
    let s = add2(a, b);
    let bb = sub2(s, a);
    [s, add2(sub2(a, sub2(s, bb)), sub2(b, bb))]
}
#[inline(always)]
fn dd_add2(a: [Pair; 2], b: [Pair; 2]) -> [Pair; 2] {
    let [hi, lo] = two_sum2(a[0], b[0]);
    quick_two_sum2(hi, add2(lo, add2(a[1], b[1])))
}
#[inline(always)]
fn dd_scale2(a: [Pair; 2], b: Pair) -> [Pair; 2] {
    let p = [a[0][0] * b[0], a[0][1] * b[1]];
    let e = [a[0][0].mul_add(b[0], -p[0]), a[0][1].mul_add(b[1], -p[1])];
    quick_two_sum2(p, add2(e, [a[1][0] * b[0], a[1][1] * b[1]]))
}

/// process_ultra's stage on two lanes.
struct DoubleDouble;

impl Kernel for DoubleDouble {
    type X = [Pair; 2];
    type V = [[Pair; 2]; 2];
    type Z = DdState;
    fn parts(band: &mut EqBand) -> (&mut [[Pair; 2]], &mut [[DdState; NUM_LANES]; MAX_STAGES], &[[f64; 5]; MAX_STAGES]) {
        (band.scratch.as_chunks_mut::<2>().0, &mut band.dd_state, &band.dd_coefficients)
    }
    fn input(a: f32, b: f32) -> [Pair; 2] {
        [[a as f64, b as f64], [0.0, 0.0]]
    }
    fn set(x: &mut [Pair; 2], lane: usize, v: f32) {
        (x[0][lane & 1], x[1][lane & 1]) = (v as f64, 0.0);
    }
    fn output(x: [Pair; 2]) -> [f32; 2] {
        [(x[0][0] + x[1][0]) as f32, (x[0][1] + x[1][1]) as f32]
    }
    fn lane<const L: usize>(x: [Pair; 2]) -> f32 {
        (x[0][L & 1] + x[1][L & 1]) as f32
    }
    fn load(a: DdState, b: DdState) -> [[Pair; 2]; 2] {
        [[[a.z1.hi, b.z1.hi], [a.z1.lo, b.z1.lo]], [[a.z2.hi, b.z2.hi], [a.z2.lo, b.z2.lo]]]
    }
    fn store(v: [[Pair; 2]; 2]) -> [DdState; 2] {
        let lane = |k: usize| DdState { z1: Dd { hi: v[0][0][k], lo: v[0][1][k] }, z2: Dd { hi: v[1][0][k], lo: v[1][1][k] } };
        [lane(0), lane(1)]
    }
    #[inline(always)]
    fn step(x: [Pair; 2], c: &LaneCoeffs, v: &mut [[Pair; 2]; 2]) -> [Pair; 2] {
        let [z1, z2] = *v;
        let neg = |p: Pair| [-p[0], -p[1]];
        let y = dd_add2(dd_scale2(x, c[0]), z1);
        *v = [dd_add2(dd_add2(dd_scale2(x, c[1]), dd_scale2(y, neg(c[3]))), z2), dd_add2(dd_scale2(x, c[2]), dd_scale2(y, neg(c[4])))];
        y
    }
    fn finish(_: &mut DdState) {}
    fn at_rest(_: &DdState) -> bool {
        false
    }
}

/// b0 = 1, b1 = b2 = a1 = a2 = +0.
const IDENTITY: [u64; 5] = [1.0f64.to_bits(), 0, 0, 0, 0];

/// +0 or a normal number. An identity stage returns it exactly (x * 1 + 0, and f32 -> f64 -> f32
/// is exact) and keeps a +0 state +0 (x * +0 and out * +0 are zeros of one sign, their difference
/// +0). -0, subnormals (which the f64 conversion flushes), infinities and NaN take the stages.
fn plain(x: f32) -> bool {
    let b = x.to_bits();
    b == 0 || ((b >> 23) & 0xff).wrapping_sub(1) < 0xfe
}

fn lanes_of(mode: StereoMode) -> [usize; 2] {
    match mode {
        StereoMode::Stereo | StereoMode::MidSide => [0, 1],
        StereoMode::Left | StereoMode::Mid => [0, 0],
        StereoMode::Right | StereoMode::Side => [1, 1],
    }
}

/// The values a band filters from one sample of its channels: lanes a and b (a one-lane band's
/// value in both).
#[inline(always)]
fn encode(mode: StereoMode, a: f32, b: f32) -> [f32; 2] {
    match mode {
        StereoMode::Stereo => [a, b],
        StereoMode::MidSide => [0.5 * (a + b), 0.5 * (a - b)],
        StereoMode::Left => [a, a],
        StereoMode::Right => [b, b],
        StereoMode::Mid => [0.5 * (a + b); 2],
        StereoMode::Side => [0.5 * (a - b); 2],
    }
}

/// Every value `mode` takes from the channels is plain.
fn plain_input(mode: StereoMode, l: &[f32], r: &[f32]) -> bool {
    fn all(l: &[f32], r: &[f32], f: impl Fn(f32, f32) -> bool) -> bool {
        l.iter().zip(r).fold(true, |ok, (&a, &b)| ok & f(a, b))
    }
    match mode {
        StereoMode::Stereo => all(l, r, |a, b| plain(a) & plain(b)),
        StereoMode::MidSide => all(l, r, |a, b| plain(0.5 * (a + b)) & plain(0.5 * (a - b))),
        StereoMode::Left => all(l, r, |a, _| plain(a)),
        StereoMode::Right => all(l, r, |_, b| plain(b)),
        StereoMode::Mid => all(l, r, |a, b| plain(0.5 * (a + b))),
        StereoMode::Side => all(l, r, |a, b| plain(0.5 * (a - b))),
    }
}

/// A band's input from its channels into `x`: both lanes, or (`lane`) one lane of a shared vector.
fn fill<K: Kernel>(mode: StereoMode, l: &[f32], r: &[f32], x: &mut [K::X], lane: Option<usize>) {
    #[inline(always)]
    fn with<K: Kernel>(l: &[f32], r: &[f32], x: &mut [K::X], lane: Option<usize>, f: impl Fn(f32, f32) -> [f32; 2]) {
        let it = l.iter().zip(r).zip(x);
        match lane {
            None => it.for_each(|((&a, &b), x)| {
                let [p, q] = f(a, b);
                *x = K::input(p, q);
            }),
            Some(k) => it.for_each(|((&a, &b), x)| K::set(x, k, f(a, b)[0])),
        }
    }
    match mode {
        StereoMode::Stereo => with::<K>(l, r, x, lane, |a, b| encode(StereoMode::Stereo, a, b)),
        StereoMode::MidSide => with::<K>(l, r, x, lane, |a, b| encode(StereoMode::MidSide, a, b)),
        StereoMode::Left => with::<K>(l, r, x, lane, |a, b| encode(StereoMode::Left, a, b)),
        StereoMode::Right => with::<K>(l, r, x, lane, |a, b| encode(StereoMode::Right, a, b)),
        StereoMode::Mid => with::<K>(l, r, x, lane, |a, b| encode(StereoMode::Mid, a, b)),
        StereoMode::Side => with::<K>(l, r, x, lane, |a, b| encode(StereoMode::Side, a, b)),
    }
}

/// The wet mix of one lane: None when the filtered signal replaces the input, else the amount.
#[inline(always)]
fn mix(dry: f32, wet: f32, w: Option<f32>) -> f32 {
    match w {
        None => wet,
        Some(w) => dry + w * (wet - dry),
    }
}

/// One sample of a band's output: the wet mix per lane, then the mid/side decode. `wet` None: the
/// band passes its input through.
#[inline(always)]
fn place(mode: StereoMode, w: [Option<f32>; 2], l: f32, r: f32, wet: Option<[f32; 2]>) -> (f32, f32) {
    match mode {
        StereoMode::Stereo => {
            let [a, b] = wet.unwrap_or([l, r]);
            (mix(l, a, w[0]), mix(r, b, w[1]))
        }
        StereoMode::MidSide => {
            let (m, s) = (0.5 * (l + r), 0.5 * (l - r));
            let [a, b] = wet.unwrap_or([m, s]);
            let (m, s) = (mix(m, a, w[0]), mix(s, b, w[1]));
            (m + s, m - s)
        }
        StereoMode::Left => (mix(l, wet.map_or(l, |w| w[0]), w[0]), r),
        StereoMode::Right => (l, mix(r, wet.map_or(r, |w| w[0]), w[0])),
        StereoMode::Mid => {
            let (m, s) = (0.5 * (l + r), 0.5 * (l - r));
            let m = mix(m, wet.map_or(m, |w| w[0]), w[0]);
            (m + s, m - s)
        }
        StereoMode::Side => {
            let (m, s) = (0.5 * (l + r), 0.5 * (l - r));
            let s = mix(s, wet.map_or(s, |w| w[0]), w[0]);
            (m + s, m - s)
        }
    }
}

/// A band's output onto its channels. `wet`: the filtered samples and, for a vector shared with
/// another chain, the band's lane in it; None when the band passes its input through. `at`: where
/// the samples start in the call, and the call's length (the wet ramp's time).
fn drain<K: Kernel>(mode: StereoMode, ramp: [Option<(f32, f32)>; 2], wet: Option<(&[K::X], Option<usize>)>, l: &mut [f32], r: &mut [f32], at: (usize, usize)) {
    if wet.is_none() && ramp == [None, None] && matches!(mode, StereoMode::Stereo | StereoMode::Left | StereoMode::Right) {
        return; // the input, bit for bit
    }
    // s + (e - s) * t with e the bits of s: (e - s) * t is +0 (t > 0), so the amount is s + 0.
    let fixed = |r: Option<(f32, f32)>| r.is_none_or(|(s, e)| s.to_bits() == e.to_bits() && s.is_finite());
    match wet {
        Some((x, lane)) if fixed(ramp[0]) && fixed(ramp[1]) => {
            // Each mix and each lane as its own loop, without per-sample branches.
            let keep = |_: f32, wet: f32| wet;
            let amount = |r: Option<(f32, f32)>| r.map(|(s, _)| s + 0.0);
            match (mode, amount(ramp[0]), amount(ramp[1])) {
                (StereoMode::Stereo | StereoMode::MidSide, a, b) => match (a, b) {
                    (None, None) => both::<K>(mode, x, l, r, keep, keep),
                    (Some(a), None) => both::<K>(mode, x, l, r, move |d, w| d + a * (w - d), keep),
                    (None, Some(b)) => both::<K>(mode, x, l, r, keep, move |d, w| d + b * (w - d)),
                    (Some(a), Some(b)) => both::<K>(mode, x, l, r, move |d, w| d + a * (w - d), move |d, w| d + b * (w - d)),
                },
                (_, a, _) => match (a, lane.is_some_and(|c| c & 1 == 1)) {
                    (None, false) => one::<K, 0>(mode, x, l, r, keep),
                    (None, true) => one::<K, 1>(mode, x, l, r, keep),
                    (Some(a), false) => one::<K, 0>(mode, x, l, r, move |d, w| d + a * (w - d)),
                    (Some(a), true) => one::<K, 1>(mode, x, l, r, move |d, w| d + a * (w - d)),
                },
            }
        }
        _ => {
            let w = |k: usize| {
                let t = (at.0 + k + 1) as f32 / at.1 as f32;
                ramp.map(|r| r.map(|(s, e)| s + (e - s) * t))
            };
            let lr = l.iter_mut().zip(r.iter_mut()).enumerate();
            match wet {
                Some((x, None)) => lr.zip(x).for_each(|((k, (l, r)), x)| (*l, *r) = place(mode, w(k), *l, *r, Some(K::output(*x)))),
                Some((x, Some(c))) => lr.zip(x).for_each(|((k, (l, r)), x)| (*l, *r) = place(mode, w(k), *l, *r, Some([K::output(*x)[c & 1]; 2]))),
                None => lr.for_each(|(k, (l, r))| (*l, *r) = place(mode, w(k), *l, *r, None)),
            }
        }
    }
}

/// `place` for the filtered samples of a two-lane band, `fa` and `fb` the wet mixes (dry, wet) of
/// lanes a and b.
#[inline(always)]
fn both<K: Kernel>(mode: StereoMode, x: &[K::X], l: &mut [f32], r: &mut [f32], fa: impl Fn(f32, f32) -> f32, fb: impl Fn(f32, f32) -> f32) {
    let lr = l.iter_mut().zip(r.iter_mut()).zip(x);
    match mode {
        StereoMode::MidSide => lr.for_each(|((l, r), x)| {
            let [a, b] = K::output(*x);
            let (m, s) = (fa(0.5 * (*l + *r), a), fb(0.5 * (*l - *r), b));
            (*l, *r) = (m + s, m - s);
        }),
        _ => lr.for_each(|((l, r), x)| {
            let [a, b] = K::output(*x);
            (*l, *r) = (fa(*l, a), fb(*r, b));
        }),
    }
}

/// `place` for the filtered samples of a one-lane band in lane `L` of the vectors, `f` its wet mix
/// (dry, wet).
#[inline(always)]
fn one<K: Kernel, const L: usize>(mode: StereoMode, x: &[K::X], l: &mut [f32], r: &mut [f32], f: impl Fn(f32, f32) -> f32) {
    match mode {
        StereoMode::Right => r.iter_mut().zip(x).for_each(|(r, x)| *r = f(*r, K::lane::<L>(*x))),
        StereoMode::Mid => l.iter_mut().zip(r.iter_mut()).zip(x).for_each(|((l, r), x)| {
            let (m, s) = (f(0.5 * (*l + *r), K::lane::<L>(*x)), 0.5 * (*l - *r));
            (*l, *r) = (m + s, m - s);
        }),
        StereoMode::Side => l.iter_mut().zip(r.iter_mut()).zip(x).for_each(|((l, r), x)| {
            let (m, s) = (0.5 * (*l + *r), f(0.5 * (*l - *r), K::lane::<L>(*x)));
            (*l, *r) = (m + s, m - s);
        }),
        _ => l.iter_mut().zip(x).for_each(|(l, x)| *l = f(*l, K::lane::<L>(*x))),
    }
}

/// A chain's band in a chain pass. The pointers stand for the band's scratch, states and lane
/// coefficients (`pair`: room for a paired band's), borrowed for the pass.
struct Member<'a, K: Kernel> {
    x: *mut K::X,
    z: *mut [K::Z; NUM_LANES],
    c: *const LaneCoeffs,
    pair: *mut LaneCoeffs,
    /// Whose channels: the pass's first chain or its second.
    chain: usize,
    mode: StereoMode,
    ramp: [Option<(f32, f32)>; 2],
    lanes: [usize; 2],
    /// 0 when the band has no coefficients yet: it passes its input through.
    stages: usize,
    band: std::marker::PhantomData<&'a mut EqBand>,
}

impl<K: Kernel> Member<'_, K> {
    /// Samples `span` of the band's scratch.
    #[allow(clippy::mut_from_ref)]
    fn x(&self, span: std::ops::Range<usize>) -> &mut [K::X] {
        // SAFETY: the scratch holds a chunk, and a pass touches a sub-block from one place at a time.
        unsafe { std::slice::from_raw_parts_mut(self.x.add(span.start), span.len()) }
    }
    /// Lane `lane` of stage `s`'s state.
    fn z(&self, s: usize, lane: usize) -> *mut K::Z {
        // SAFETY: s < stages <= MAX_STAGES and lane < NUM_LANES.
        unsafe { self.z.add(s).cast::<K::Z>().add(lane % NUM_LANES) }
    }
}

/// A band of a chain pass, in one chain or in both of a side-by-side pass.
struct Slot<'a, K: Kernel> {
    m: [Option<Member<'a, K>>; 2],
    /// One-lane bands of both chains with as many stages: one vector in the first one's scratch,
    /// the first chain in lane a, the second in lane b.
    paired: bool,
    /// Diagonal position: the band works on sub-block u at step pos + u, all its stages.
    pos: usize,
    /// Every stage is the identity and every state +0: a sub-block of plain input passes through.
    /// Cleared by the first sub-block that is not plain; the stages take that one and the rest.
    /// Running them on plain input gives the same bits, so two chains' bands share the flag.
    clean: bool,
    /// Sub-blocks the identity shortcut passed through.
    skip: u64,
}

/// A chain's channels in a chain pass.
type Io<'a> = (&'a mut [f32], &'a mut [f32]);

impl<K: Kernel> Slot<'_, K> {
    /// Sub-block `u` (samples `span`) of the band's input into its first stage.
    fn input(&mut self, u: usize, span: std::ops::Range<usize>, io: &[Option<Io<'_>>; 2]) {
        let ch = |m: &Member<'_, K>| io[m.chain & 1].as_ref().map(|(l, r)| (&l[span.clone()], &r[span.clone()]));
        if self.clean {
            if self.m.iter().flatten().all(|m| ch(m).is_some_and(|(l, r)| plain_input(m.mode, l, r))) {
                self.skip |= 1 << u;
                return;
            }
            self.clean = false;
        }
        match &self.m {
            [Some(a), Some(b)] if self.paired => {
                let x = a.x(span.clone());
                for (m, lane) in [(b, 1), (a, 0)] {
                    if let Some((l, r)) = ch(m) {
                        fill::<K>(m.mode, l, r, x, Some(lane));
                    }
                }
            }
            m => {
                for m in m.iter().flatten().filter(|m| m.stages > 0) {
                    if let Some((l, r)) = ch(m) {
                        fill::<K>(m.mode, l, r, m.x(span.clone()), None);
                    }
                }
            }
        }
    }

    /// The stage jobs of sub-block `u`: each member's stages in order (see run_jobs).
    fn jobs(&self, u: usize, (block, n): (usize, usize), jobs: &mut [Job<K>; MAX_JOBS], count: &mut usize) {
        if (self.skip >> u) & 1 != 0 {
            return;
        }
        let len = block.min(n - u * block);
        let last = (u + 1) * block >= n;
        let mut push = |m: &Member<'_, K>, s: usize, zb: *mut K::Z| {
            if let Some(j) = jobs.get_mut(*count) {
                // SAFETY: u < units, so the sub-block starts inside the chunk; s < stages.
                *j = Job { x: unsafe { m.x.add(u * block) }, len, last, c: unsafe { m.c.add(s) }, za: m.z(s, m.lanes[0]), zb };
                *count += 1;
            }
        };
        match &self.m {
            [Some(a), Some(b)] if self.paired => {
                for s in 0..a.stages {
                    push(a, s, b.z(s, b.lanes[0]));
                }
            }
            m => {
                for m in m.iter().flatten() {
                    for s in 0..m.stages {
                        push(m, s, m.z(s, m.lanes[1]));
                    }
                }
            }
        }
    }

    /// Sub-block `u` (samples `span`) of the band's output onto the channels.
    fn output(&self, u: usize, span: std::ops::Range<usize>, io: &mut [Option<Io<'_>>; 2], at: (usize, usize)) {
        let ran = (self.skip >> u) & 1 == 0;
        for (k, m) in self.m.iter().enumerate() {
            let Some(m) = m else { continue };
            let Some((l, r)) = io[m.chain & 1].as_mut() else { continue };
            // Plain input the identity stages passed through: a wet mix of it with itself gives
            // it back (x + w * +0, w finite), so only a mid/side decode changes the samples.
            if !ran && m.ramp.iter().flatten().all(|(s, e)| s.abs() <= 1.0e3 && e.abs() <= 1.0e3) {
                if !matches!(m.mode, StereoMode::Stereo | StereoMode::Left | StereoMode::Right) {
                    l[span.clone()].iter_mut().zip(&mut r[span.clone()]).for_each(|(l, r)| {
                        let (m, s) = (0.5 * (*l + *r), 0.5 * (*l - *r));
                        (*l, *r) = (m + s, m - s);
                    });
                }
                continue;
            }
            let wet = match &self.m {
                [Some(a), _] if self.paired => ran.then(|| (&*a.x(span.clone()), Some(k))),
                _ => (ran && m.stages > 0).then(|| (&*m.x(span.clone()), None)),
            };
            drain::<K>(m.mode, m.ramp, wet, &mut l[span.clone()], &mut r[span.clone()], (at.0 + span.start, at.1));
        }
    }
}

/// One stage over `len` samples at `x`: lane a of state `za` and lane b of `zb` (one band's own
/// lanes, or one lane of each chain's band). `last`: the chunk's last samples, after which the
/// states snap.
struct Job<K: Kernel> {
    x: *mut K::X,
    len: usize,
    last: bool,
    c: *const LaneCoeffs,
    za: *mut K::Z,
    zb: *mut K::Z,
}

impl<K: Kernel> Clone for Job<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K: Kernel> Copy for Job<K> {}

impl<K: Kernel> Job<K> {
    const NONE: Self = Self { x: std::ptr::null_mut(), len: 0, last: false, c: std::ptr::null(), za: std::ptr::null_mut(), zb: std::ptr::null_mut() };
}

/// A chain's part of one chain pass.
struct PassIo<'a> {
    bands: &'a mut [EqBand],
    links: &'a [Link],
    l: &'a mut [f32],
    r: &'a mut [f32],
    mono: bool,
}

/// The chain's length: `right` None is mono.
fn chain_len(c: &ChainIo<'_>) -> usize {
    c.right.as_deref().map_or(c.left.len(), |r| r.len().min(c.left.len()))
}

/// The links run as one pass: bands in increasing order, one kind of arithmetic.
fn one_pass(c: &ChainIo<'_>) -> bool {
    let ultra = |k: &Link| c.bands.get(k.band).map(|b| b.ultra);
    c.links.len() <= MAX_LINKS && c.links.windows(2).all(|w| w[1].band > w[0].band) && c.links.iter().all(|k| ultra(k).is_some() && ultra(k) == c.links.first().and_then(ultra))
}

/// Two chains `process_chains` runs side by side.
fn side_by_side(a: &ChainIo<'_>, b: &ChainIo<'_>) -> bool {
    let kind = |c: &ChainIo<'_>| c.links.first().and_then(|k| c.bands.get(k.band)).map(|b| b.ultra);
    chain_len(a) == chain_len(b) && !a.links.is_empty() && a.links.len() == b.links.len() && a.links.iter().zip(b.links).all(|(x, y)| x.band == y.band) && one_pass(a) && one_pass(b) && kind(a) == kind(b)
}

/// One chain's chunks and passes, or two chains' side by side (`side_by_side`).
fn run_chains(mut a: ChainIo<'_>, mut b: Option<ChainIo<'_>>) {
    let n = chain_len(&a);
    let (mut spare_a, mut spare_b);
    // A pass borrows its bands in increasing order and runs one kind of arithmetic.
    let ultra = |bands: &[EqBand], k: &Link| bands.get(k.band).is_some_and(|b| b.ultra);
    for c0 in (0..n).step_by(MAX_CHUNK) {
        let c1 = (c0 + MAX_CHUNK).min(n);
        let mono_a = a.right.is_none();
        let ra: &mut [f32] = match a.right.as_deref_mut() {
            Some(r) => &mut r[c0..c1],
            None => {
                spare_a = [0.0f32; MAX_CHUNK];
                &mut spare_a[..c1 - c0]
            }
        };
        let la = &mut a.left[c0..c1];
        if let Some(b) = b.as_mut() {
            let mono_b = b.right.is_none();
            let rb: &mut [f32] = match b.right.as_deref_mut() {
                Some(r) => &mut r[c0..c1],
                None => {
                    spare_b = [0.0f32; MAX_CHUNK];
                    &mut spare_b[..c1 - c0]
                }
            };
            let kind = a.links.first().is_some_and(|k| ultra(a.bands, k));
            let io = [Some(PassIo { bands: &mut *a.bands, links: a.links, l: la, r: ra, mono: mono_a }), Some(PassIo { bands: &mut *b.bands, links: b.links, l: &mut b.left[c0..c1], r: rb, mono: mono_b })];
            if kind {
                chain_pass::<DoubleDouble>(io, (c0, n));
            } else {
                chain_pass::<Biquad>(io, (c0, n));
            }
            continue;
        }
        let links = a.links;
        let mut start = 0;
        while start < links.len() {
            let kind = ultra(a.bands, &links[start]);
            let mut end = start + 1;
            while end < links.len() && end - start < MAX_LINKS && links[end].band > links[end - 1].band && ultra(a.bands, &links[end]) == kind {
                end += 1;
            }
            let io = [Some(PassIo { bands: &mut *a.bands, links: &links[start..end], l: &mut *la, r: &mut *ra, mono: mono_a }), None];
            if kind {
                chain_pass::<DoubleDouble>(io, (c0, n));
            } else {
                chain_pass::<Biquad>(io, (c0, n));
            }
            start = end;
        }
    }
}

/// A chain's band `link` as a member of a pass, and whether its stages are resting identities.
fn member<'a, K: Kernel>(band: &'a mut EqBand, link: &Link, mono: bool, chain: usize) -> (Member<'a, K>, bool) {
    let mode = if mono { StereoMode::Left } else { link.mode };
    let lanes = lanes_of(mode);
    let stages = if band.coefficients_ready { band.active_stage_count.min(MAX_STAGES) } else { 0 };
    let (lc, pair) = (band.lane_coeffs.as_ptr(), band.pair_coeffs.as_mut_ptr());
    let (x, z, c) = K::parts(band);
    let identity = stages > 0 && c[..stages].iter().all(|c| c.map(f64::to_bits) == IDENTITY);
    let clean = identity && z[..stages].iter().all(|z| lanes.iter().all(|&k| K::at_rest(&z[k])));
    let member = Member { x: x.as_mut_ptr(), z: z.as_mut_ptr(), c: lc, pair, chain, mode, ramp: link.ramp, lanes, stages, band: std::marker::PhantomData };
    (member, clean)
}

/// A chain's bands not taken yet by a pass, its links and whether it is mono.
type Bands<'a> = (std::iter::Enumerate<std::slice::IterMut<'a, EqBand>>, &'a [Link], bool);

/// The pass's links (bands in increasing order; for two chains, the same bands) over their
/// channels: see process_chain.
fn chain_pass<K: Kernel>(io: [Option<PassIo<'_>>; 2], at: (usize, usize)) {
    let n = io.iter().flatten().map(|c| c.l.len().min(c.r.len())).min().unwrap_or(0);
    if n == 0 {
        return;
    }
    // Two chains have about twice the stages per band: half the sub-blocks keep about as many
    // jobs per step, at twice the samples per job.
    let block = n.div_ceil(if io[1].is_some() { SUB_BLOCKS / 2 } else { SUB_BLOCKS });
    let units = n.div_ceil(block);
    let mut chans: [Option<Io<'_>>; 2] = [None, None];
    let mut found: [Option<Bands<'_>>; 2] = [None, None];
    for (k, c) in io.into_iter().enumerate() {
        if let Some(c) = c {
            chans[k] = Some((c.l, c.r));
            found[k] = Some((c.bands.iter_mut().enumerate(), c.links, c.mono));
        }
    }
    let mut slots: [Option<Slot<'_, K>>; MAX_LINKS] = Default::default();
    let mut count = 0;
    let links = found[0].as_ref().map_or(0, |f| f.1.len());
    for (j, slot) in slots.iter_mut().enumerate().take(links) {
        let mut m: [Option<Member<'_, K>>; 2] = [None, None];
        let mut clean = true;
        for (k, f) in found.iter_mut().enumerate() {
            let Some((bands, links, mono)) = f else { continue };
            let Some(link) = links.get(j) else { continue };
            if let Some((_, band)) = bands.find(|(i, _)| *i == link.band) {
                let (member, c) = member::<K>(band, link, *mono, k);
                clean &= c;
                m[k] = Some(member);
            }
        }
        let Some(m0) = m[0].as_ref() else { break };
        let one_lane = |m: &Member<'_, K>| m.lanes[0] == m.lanes[1];
        let paired = m[1].as_ref().is_some_and(|m1| m0.stages > 0 && m1.stages == m0.stages && one_lane(m0) && one_lane(m1));
        if let [Some(a), Some(b)] = &mut m
            && paired
        {
            for s in 0..a.stages {
                // SAFETY: two bands' own coefficients and the first one's room, s < stages.
                let (p, ca, cb) = unsafe { (&mut *a.pair.add(s), &*a.c.add(s), &*b.c.add(s)) };
                *p = std::array::from_fn(|i| [ca[i][0], cb[i][1]]);
            }
            a.c = a.pair;
        }
        *slot = Some(Slot { m, paired, pos: count, clean, skip: 0 });
        count += 1;
    }
    let slots = &mut slots[..count];
    // Resting identity stages and bands without a design leave plain input as it is.
    let still = |s: &Slot<'_, K>| s.m.iter().flatten().all(|m| (s.clean || m.stages == 0) && m.ramp == [None, None] && matches!(m.mode, StereoMode::Stereo | StereoMode::Left | StereoMode::Right));
    let all_plain = |x: &[f32]| x[..n].iter().fold(true, |ok, &v| ok & plain(v));
    if slots.iter().flatten().all(still) && chans.iter().flatten().all(|(l, r)| all_plain(l) && all_plain(r)) {
        return;
    }
    let span = |u: usize| u * block..((u + 1) * block).min(n);
    let mut jobs = [Job::<K>::NONE; MAX_JOBS];
    for tau in 0..count + units - 1 {
        // Band j works on sub-block tau - j, so bands tau - units + 1 ..= tau are live.
        let active = &mut slots[(tau + 1).saturating_sub(units)..(tau + 1).min(count)];
        for s in active.iter_mut().flatten() {
            let u = tau - s.pos;
            s.input(u, span(u), &chans);
        }
        let mut k = 0;
        for s in active.iter().flatten() {
            s.jobs(tau - s.pos, (block, n), &mut jobs, &mut k);
        }
        // SAFETY: the jobs are distinct stages of the pass's bands, on distinct sub-blocks for
        // distinct bands; a band's stages run in order.
        unsafe { run_batch(&jobs[..k]) };
        for s in active.iter().flatten() {
            let u = tau - s.pos;
            s.output(u, span(u), &mut chans, at);
        }
    }
}

/// Step k of run_jobs for the jobs that hold sample k - off (a separate function, so it always
/// inlines and the states stay in registers).
///
/// Safety: as run_batch's.
#[inline(always)]
unsafe fn guarded<K: Kernel, const G: usize>(k: usize, (off, len, base): (&[usize; G], &[usize; G], &[*mut K::X; G]), cs: &[LaneCoeffs; G], v: &mut [K::V; G]) {
    for g in 0..G {
        if off[g] <= k && k < off[g] + len[g] {
            // SAFETY: inside job g's samples.
            unsafe {
                let x = base[g].wrapping_add(k);
                *x = K::step(*x, &cs[g], &mut v[g]);
            }
        }
    }
}

/// Runs the jobs interleaved in even groups of at most GROUP, the groups in order, so a stage in a
/// later group runs after the one before it.
///
/// Safety: every job's samples and states are live; jobs share them only as one band's stages, in
/// order.
unsafe fn run_batch<K: Kernel>(jobs: &[Job<K>]) {
    let groups = jobs.len().div_ceil(GROUP);
    if groups == 0 {
        return;
    }
    let (size, extra) = (jobs.len() / groups, jobs.len() % groups);
    let mut rest = jobs;
    for g in 0..groups {
        let (group, tail) = rest.split_at(size + usize::from(g < extra));
        rest = tail;
        // SAFETY: as the caller's.
        unsafe {
            match group.len() {
                1 => run_jobs::<K, 1>(group),
                2 => run_jobs::<K, 2>(group),
                3 => run_jobs::<K, 3>(group),
                4 => run_jobs::<K, 4>(group),
                5 => run_jobs::<K, 5>(group),
                6 => run_jobs::<K, 6>(group),
                7 => run_jobs::<K, 7>(group),
                _ => run_jobs::<K, 8>(group),
            }
        }
    }
}

/// G stage recurrences interleaved sample by sample so their latency chains overlap. A job on the
/// samples of the job before it (the band's next stage) runs one sample behind it: step k takes
/// sample k - off of each job, off counting the jobs before it on those samples.
///
/// Safety: as run_batch's.
#[inline(always)]
unsafe fn run_jobs<K: Kernel, const G: usize>(jobs: &[Job<K>]) {
    let Ok(jobs) = <&[Job<K>; G]>::try_from(jobs) else { return };
    // SAFETY: as the caller's; a one-lane band's two lanes are one state, read twice.
    let mut v = jobs.map(|j| unsafe { K::load(*j.za, *j.zb) });
    // Out of the job list, which the stores could alias.
    let cs = jobs.map(|j| unsafe { *j.c });
    let mut off = [0usize; G];
    for g in 1..G {
        if jobs[g].x == jobs[g - 1].x {
            off[g] = off[g - 1] + 1;
        }
    }
    // Sample k of job g is at base[g] + k, for off[g] <= k < off[g] + len.
    let base: [*mut K::X; G] = std::array::from_fn(|g| jobs[g].x.wrapping_sub(off[g]));
    let len = jobs.map(|j| j.len);
    let (lo, hi, end) = (0..G).fold((0, usize::MAX, 0), |(lo, hi, end), g| (lo.max(off[g]), hi.min(off[g] + len[g]), end.max(off[g] + len[g])));
    for k in 0..lo.min(end) {
        // SAFETY: as the caller's.
        unsafe { guarded::<K, G>(k, (&off, &len, &base), &cs, &mut v) };
    }
    for k in lo..hi.max(lo) {
        for ((x, c), v) in base.iter().zip(&cs).zip(&mut v) {
            // SAFETY: every job's samples hold k.
            unsafe {
                let x = x.wrapping_add(k);
                *x = K::step(*x, c, v);
            }
        }
    }
    for k in hi.max(lo)..end {
        // SAFETY: as the caller's.
        unsafe { guarded::<K, G>(k, (&off, &len, &base), &cs, &mut v) };
    }
    for (j, v) in jobs.iter().zip(v) {
        let [mut a, mut b] = K::store(v);
        if j.last {
            K::finish(&mut a);
            K::finish(&mut b);
        }
        // SAFETY: as above; with one state, lane a is written last.
        unsafe {
            *j.zb = b;
            *j.za = a;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything a design leaves in a band, as bits.
    fn design_bits(b: &EqBand) -> (Vec<u64>, usize, [u32; 3], i32, bool, String) {
        let lanes = b.lane_coeffs.iter().flatten().flatten().map(|x| x.to_bits());
        let c = b.coeffs.iter().chain(&b.dd_coefficients).flatten().map(|x| x.to_bits()).chain(lanes).collect();
        let fields = [b.applied_frequency, b.applied_gain, b.applied_q].map(f32::to_bits);
        (c, b.active_stage_count, fields, b.applied_slope, b.coefficients_ready, format!("{:?} {:?}", b.applied_type, b.design_key))
    }

    /// Digital+ changes the stages at the same frequency, gain, Q and type: the band must design them
    /// then, not keep the stages it had (a band made for the defaults, then given Digital+, did not).
    #[test]
    fn digital_plus_steps_redesign_at_unchanged_inputs() {
        let mut b = EqBand::default();
        b.prepare(48_000.0);
        assert!(b.apply_if_changed(FilterType::Bell, 1_000.0, 6.0, 1.0, 12));
        let plain = b.active_stage_count;
        b.set_digital_plus_steps(2);
        assert!(
            b.apply_if_changed(FilterType::Bell, 1_000.0, 6.0, 1.0, 12),
            "no redesign for new steps"
        );
        assert!(b.active_stage_count > plain, "the stages for Digital+ are missing");
        assert!(
            !b.apply_if_changed(FilterType::Bell, 1_000.0, 6.0, 1.0, 12),
            "an unchanged design is designed again"
        );
    }

    /// A band given its twin's design ends as the band that designs it: copied for the twin's own
    /// inputs, designed for any other (here another gain), with and without Digital+.
    #[test]
    fn apply_like_matches_designing() {
        let band = |steps: i32, prior: Option<FilterType>| {
            let mut b = EqBand::default();
            b.prepare(96000.0);
            b.set_digital_plus_steps(steps);
            if let Some(ty) = prior {
                b.apply_if_changed(ty, 300.0, -2.0, 2.0, 24);
            }
            b
        };
        for steps in [0, 2] {
            for (ty, gain) in [(FilterType::Bell, 3.5), (FilterType::LowShelf, -6.0), (FilterType::HighCut, 0.0)] {
                let mut main = band(steps, None);
                main.apply_if_changed(ty, 1200.0, gain, 0.9, 24);
                for (tail_gain, prior) in [(gain, None), (gain, Some(FilterType::Bell)), (gain, Some(ty)), (gain - 3.0, None)] {
                    let (mut copied, mut designed) = (band(steps, prior), band(steps, prior));
                    let changed = copied.apply_like(&main, ty, 1200.0, tail_gain, 0.9, 24);
                    assert_eq!(changed, designed.apply_if_changed(ty, 1200.0, tail_gain, 0.9, 24));
                    assert_eq!(design_bits(&copied), design_bits(&designed), "{ty:?} {gain} -> {tail_gain}, prior {prior:?}, steps {steps}");
                }
            }
        }
    }
}
