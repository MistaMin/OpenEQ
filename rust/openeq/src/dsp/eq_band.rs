//! Audio-thread filter state for one band (port of Source/EQBand.h).
//! The biquad cascade runs in double; samples enter and leave as f32. Allocation-free.

use super::response_model::{self as rm, FilterType, NormalizedStage, StereoMode, MAX_STAGES};

pub const NUM_LANES: usize = 4; // 0/1 = left/mid, right/side; 2/3 = the split second path
pub const MAX_CHUNK: usize = 512;
/// A chain call cuts each chunk into this many sub-blocks; that many band stages run interleaved.
const SUB_BLOCKS: usize = 8;
/// Bands in one chain pass; a longer chain runs as consecutive passes.
const MAX_LINKS: usize = 32;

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

pub struct EqBand {
    ultra: bool,
    dd_coefficients: [[f64; 5]; MAX_STAGES],
    dd_state: [[DdState; NUM_LANES]; MAX_STAGES],
    /// Installed, normalised coefficients b0 b1 b2 a1 a2.
    coeffs: [[f64; 5]; MAX_STAGES],
    biquad_state: [[[f64; 2]; NUM_LANES]; MAX_STAGES],
    /// A chain call's samples in flight through this band (lanes a and b; in ultra, hi then lo).
    scratch: [[f64; 2]; 2 * MAX_CHUNK],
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
    /// chunk is cut into sub-blocks and the chain's stages run on a diagonal: the chain's stage j
    /// works on sub-block u at step u + j. Stages at one step are independent and run
    /// interleaved; every stage still sees its samples in order and snaps at the chunk's end.
    pub fn process_chain(bands: &mut [EqBand], links: &[Link], left: &mut [f32], mut right: Option<&mut [f32]>) {
        let n = right.as_deref().map_or(left.len(), |r| r.len().min(left.len()));
        let mut spare;
        for c0 in (0..n).step_by(MAX_CHUNK) {
            let c1 = (c0 + MAX_CHUNK).min(n);
            let l = &mut left[c0..c1];
            let (r, mono) = match right.as_deref_mut() {
                Some(r) => (&mut r[c0..c1], false),
                None => {
                    spare = [0.0f32; MAX_CHUNK];
                    (&mut spare[..c1 - c0], true)
                }
            };
            // A pass borrows its bands in increasing order and runs one kind of arithmetic.
            let ultra = |bands: &[EqBand], k: &Link| bands.get(k.band).is_some_and(|b| b.ultra);
            let mut start = 0;
            while start < links.len() {
                let kind = ultra(bands, &links[start]);
                let mut end = start + 1;
                while end < links.len() && end - start < MAX_LINKS && links[end].band > links[end - 1].band && ultra(bands, &links[end]) == kind {
                    end += 1;
                }
                if kind {
                    chain_pass::<DoubleDouble>(bands, &links[start..end], l, r, mono, (c0, n));
                } else {
                    chain_pass::<Biquad>(bands, &links[start..end], l, r, mono, (c0, n));
                }
                start = end;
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

/// A stage's arithmetic in a chain pass, on lanes a and b side by side: each lane gets exactly the
/// one-lane code's operations in its order. A one-lane band runs its lane in both; the copy
/// computes the same bits.
trait Kernel {
    /// One sample of lanes a and b between stages.
    type X: Copy + Default;
    /// A stage's running state on lanes a and b.
    type V: Copy + Default;
    /// A stage's stored state for one lane.
    type Z;
    #[allow(clippy::type_complexity)]
    fn parts(band: &mut EqBand) -> (&mut [Self::X], &mut [[Self::Z; NUM_LANES]; MAX_STAGES], &[[f64; 5]; MAX_STAGES]);
    fn input(a: f32, b: f32) -> Self::X;
    fn output(x: Self::X) -> [f32; 2];
    fn load(z: &[Self::Z; NUM_LANES], lanes: [usize; 2]) -> Self::V;
    fn store(z: &mut [Self::Z; NUM_LANES], lanes: [usize; 2], v: Self::V);
    fn step(x: Self::X, c: &[f64; 5], v: &mut Self::V) -> Self::X;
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
    fn output(x: [f64; 2]) -> [f32; 2] {
        [x[0] as f32, x[1] as f32]
    }
    fn load(z: &[[f64; 2]; NUM_LANES], [a, b]: [usize; 2]) -> [[f64; 2]; 2] {
        [[z[a][0], z[b][0]], [z[a][1], z[b][1]]]
    }
    fn store(z: &mut [[f64; 2]; NUM_LANES], [a, b]: [usize; 2], v: [[f64; 2]; 2]) {
        z[b] = [v[0][1], v[1][1]];
        z[a] = [v[0][0], v[1][0]];
    }
    #[inline(always)]
    fn step(x: [f64; 2], c: &[f64; 5], v: &mut [[f64; 2]; 2]) -> [f64; 2] {
        let [b0, b1, b2, a1, a2] = *c;
        let [z1, z2] = *v;
        let out = [x[0] * b0 + z1[0], x[1] * b0 + z1[1]];
        *v = [[x[0] * b1 - out[0] * a1 + z2[0], x[1] * b1 - out[1] * a1 + z2[1]], [x[0] * b2 - out[0] * a2, x[1] * b2 - out[1] * a2]];
        out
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
fn dd_scale2(a: [Pair; 2], b: f64) -> [Pair; 2] {
    let p = [a[0][0] * b, a[0][1] * b];
    let e = [a[0][0].mul_add(b, -p[0]), a[0][1].mul_add(b, -p[1])];
    quick_two_sum2(p, add2(e, [a[1][0] * b, a[1][1] * b]))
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
    fn output(x: [Pair; 2]) -> [f32; 2] {
        [(x[0][0] + x[1][0]) as f32, (x[0][1] + x[1][1]) as f32]
    }
    fn load(z: &[DdState; NUM_LANES], [a, b]: [usize; 2]) -> [[Pair; 2]; 2] {
        let (za, zb) = (z[a], z[b]);
        [[[za.z1.hi, zb.z1.hi], [za.z1.lo, zb.z1.lo]], [[za.z2.hi, zb.z2.hi], [za.z2.lo, zb.z2.lo]]]
    }
    fn store(z: &mut [DdState; NUM_LANES], [a, b]: [usize; 2], v: [[Pair; 2]; 2]) {
        let lane = |k: usize| DdState { z1: Dd { hi: v[0][0][k], lo: v[0][1][k] }, z2: Dd { hi: v[1][0][k], lo: v[1][1][k] } };
        z[b] = lane(1);
        z[a] = lane(0);
    }
    #[inline(always)]
    fn step(x: [Pair; 2], c: &[f64; 5], v: &mut [[Pair; 2]; 2]) -> [Pair; 2] {
        let [z1, z2] = *v;
        let y = dd_add2(dd_scale2(x, c[0]), z1);
        *v = [dd_add2(dd_add2(dd_scale2(x, c[1]), dd_scale2(y, -c[3])), z2), dd_add2(dd_scale2(x, c[2]), dd_scale2(y, -c[4]))];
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

/// A band in a chain pass.
struct Pass<'a, K: Kernel> {
    x: &'a mut [K::X],
    z: &'a mut [[K::Z; NUM_LANES]; MAX_STAGES],
    c: &'a [[f64; 5]; MAX_STAGES],
    mode: StereoMode,
    ramp: [Option<(f32, f32)>; 2],
    lanes: [usize; 2],
    /// 0 when the band has no coefficients yet: it passes its input through.
    stages: usize,
    /// Diagonal positions of the first and the last stage.
    first: usize,
    last: usize,
    /// Every stage is the identity and every state +0: a sub-block of plain input passes through.
    /// Cleared by the first sub-block that is not plain; the stages take that one and the rest.
    clean: bool,
    /// Sub-blocks the identity shortcut passed through.
    skip: u32,
}

/// One stage over one sub-block.
struct Job<'a, K: Kernel> {
    x: &'a mut [K::X],
    c: &'a [f64; 5],
    z: Option<&'a mut [K::Z; NUM_LANES]>,
    lanes: [usize; 2],
}

impl<K: Kernel> Default for Job<'_, K> {
    fn default() -> Self {
        Self { x: &mut [], c: &[0.0; 5], z: None, lanes: [0; 2] }
    }
}

/// One sample of a band's output: the wet ramp, then the mid/side decode. `wet` None: the band
/// passes its input through.
#[inline(always)]
fn place(mode: StereoMode, ramp: [Option<(f32, f32)>; 2], l: f32, r: f32, wet: Option<[f32; 2]>, t: f32) -> (f32, f32) {
    let mix = |dry: f32, wet: f32, ramp: Option<(f32, f32)>| match ramp {
        None => wet,
        Some((s, e)) => dry + (s + (e - s) * t) * (wet - dry),
    };
    match mode {
        StereoMode::Stereo => {
            let [a, b] = wet.unwrap_or([l, r]);
            (mix(l, a, ramp[0]), mix(r, b, ramp[1]))
        }
        StereoMode::MidSide => {
            let (m, s) = (0.5 * (l + r), 0.5 * (l - r));
            let [a, b] = wet.unwrap_or([m, s]);
            let (m, s) = (mix(m, a, ramp[0]), mix(s, b, ramp[1]));
            (m + s, m - s)
        }
        StereoMode::Left => (mix(l, wet.map_or(l, |w| w[0]), ramp[0]), r),
        StereoMode::Right => (l, mix(r, wet.map_or(r, |w| w[0]), ramp[0])),
        StereoMode::Mid => {
            let (m, s) = (0.5 * (l + r), 0.5 * (l - r));
            let m = mix(m, wet.map_or(m, |w| w[0]), ramp[0]);
            (m + s, m - s)
        }
        StereoMode::Side => {
            let (m, s) = (0.5 * (l + r), 0.5 * (l - r));
            let s = mix(s, wet.map_or(s, |w| w[0]), ramp[0]);
            (m + s, m - s)
        }
    }
}

impl<K: Kernel> Pass<'_, K> {
    /// Sub-block `u` (samples `span`) of the band's input into its first stage.
    fn input(&mut self, u: usize, span: std::ops::Range<usize>, l: &[f32], r: &[f32]) {
        let (l, r) = (&l[span.clone()], &r[span.clone()]);
        if self.clean {
            let all = |f: &dyn Fn(f32, f32) -> bool| l.iter().zip(r).fold(true, |ok, (&a, &b)| ok & f(a, b));
            let plain_input = match self.mode {
                StereoMode::Stereo => all(&|a, b| plain(a) & plain(b)),
                StereoMode::MidSide => all(&|a, b| plain(0.5 * (a + b)) & plain(0.5 * (a - b))),
                StereoMode::Left => all(&|a, _| plain(a)),
                StereoMode::Right => all(&|_, b| plain(b)),
                StereoMode::Mid => all(&|a, b| plain(0.5 * (a + b))),
                StereoMode::Side => all(&|a, b| plain(0.5 * (a - b))),
            };
            if plain_input {
                self.skip |= 1 << u;
                return;
            }
            self.clean = false;
        }
        if self.stages == 0 {
            return;
        }
        let x = l.iter().zip(r).zip(&mut self.x[span]);
        match self.mode {
            StereoMode::Stereo => x.for_each(|((&a, &b), x)| *x = K::input(a, b)),
            StereoMode::MidSide => x.for_each(|((&a, &b), x)| *x = K::input(0.5 * (a + b), 0.5 * (a - b))),
            StereoMode::Left => x.for_each(|((&a, _), x)| *x = K::input(a, a)),
            StereoMode::Right => x.for_each(|((_, &b), x)| *x = K::input(b, b)),
            StereoMode::Mid => x.for_each(|((&a, &b), x)| *x = K::input(0.5 * (a + b), 0.5 * (a + b))),
            StereoMode::Side => x.for_each(|((&a, &b), x)| *x = K::input(0.5 * (a - b), 0.5 * (a - b))),
        }
    }

    /// Sub-block `u` (samples `span`) of the band's output onto the channels.
    /// `at`: where the channels start in the call, and the call's length (the wet ramp's time).
    fn output(&self, u: usize, span: std::ops::Range<usize>, l: &mut [f32], r: &mut [f32], at: (usize, usize)) {
        let wet = self.stages > 0 && (self.skip >> u) & 1 == 0;
        if !wet && self.ramp == [None, None] && matches!(self.mode, StereoMode::Stereo | StereoMode::Left | StereoMode::Right) {
            return; // the input, bit for bit
        }
        let (mode, ramp) = (self.mode, self.ramp);
        let t = |k: usize| (at.0 + span.start + k + 1) as f32 / at.1 as f32;
        let (l, r, x) = (&mut l[span.clone()], &mut r[span.clone()], &self.x[span.clone()]);
        let lr = l.iter_mut().zip(r.iter_mut()).zip(x);
        // The full-wet cases without per-sample branches; the same arithmetic as place.
        match (mode, ramp[0].or(ramp[1])) {
            (StereoMode::Stereo, None) if wet => lr.for_each(|((l, r), x)| [*l, *r] = K::output(*x)),
            (StereoMode::Left, None) if wet => l.iter_mut().zip(x).for_each(|(l, x)| *l = K::output(*x)[0]),
            (StereoMode::Right, None) if wet => r.iter_mut().zip(x).for_each(|(r, x)| *r = K::output(*x)[0]),
            (StereoMode::MidSide, None) if wet => lr.for_each(|((l, r), x)| {
                let [m, s] = K::output(*x);
                (*l, *r) = (m + s, m - s);
            }),
            (StereoMode::Mid, None) if wet => lr.for_each(|((l, r), x)| {
                let (m, s) = (K::output(*x)[0], 0.5 * (*l - *r));
                (*l, *r) = (m + s, m - s);
            }),
            (StereoMode::Side, None) if wet => lr.for_each(|((l, r), x)| {
                let (m, s) = (0.5 * (*l + *r), K::output(*x)[0]);
                (*l, *r) = (m + s, m - s);
            }),
            _ if wet => lr.enumerate().for_each(|(k, ((l, r), x))| (*l, *r) = place(mode, ramp, *l, *r, Some(K::output(*x)), t(k))),
            _ => l.iter_mut().zip(r.iter_mut()).enumerate().for_each(|(k, (l, r))| (*l, *r) = place(mode, ramp, *l, *r, None, t(k))),
        }
    }
}

/// `links` (bands in increasing order) over the channels: see process_chain.
fn chain_pass<K: Kernel>(bands: &mut [EqBand], links: &[Link], l: &mut [f32], r: &mut [f32], mono: bool, at: (usize, usize)) {
    let n = l.len().min(r.len());
    if n == 0 {
        return;
    }
    let block = n.div_ceil(SUB_BLOCKS);
    let units = n.div_ceil(block);
    let mut passes: [Option<Pass<'_, K>>; MAX_LINKS] = Default::default();
    let mut count = 0;
    let mut next = 0;
    let mut found = bands.iter_mut().enumerate();
    for (slot, link) in passes.iter_mut().zip(links) {
        let Some((_, band)) = found.find(|(i, _)| *i == link.band) else { break };
        let mode = if mono { StereoMode::Left } else { link.mode };
        let lanes = match mode {
            StereoMode::Stereo | StereoMode::MidSide => [0, 1],
            StereoMode::Left | StereoMode::Mid => [0, 0],
            StereoMode::Right | StereoMode::Side => [1, 1],
        };
        let stages = if band.coefficients_ready { band.active_stage_count.min(MAX_STAGES) } else { 0 };
        let (x, z, c) = K::parts(band);
        let identity = stages > 0 && c[..stages].iter().all(|c| c.map(f64::to_bits) == IDENTITY);
        let clean = identity && z[..stages].iter().all(|z| lanes.iter().all(|&k| K::at_rest(&z[k])));
        let span = stages.max(1);
        *slot = Some(Pass { x, z, c, mode, ramp: link.ramp, lanes, stages, first: next, last: next + span - 1, clean, skip: 0 });
        next += span;
        count += 1;
    }
    let passes = &mut passes[..count];
    // Resting identity stages and bands without a design leave plain input as it is.
    let still = |p: &Pass<'_, K>| (p.clean || p.stages == 0) && p.ramp == [None, None] && matches!(p.mode, StereoMode::Stereo | StereoMode::Left | StereoMode::Right);
    let all_plain = |x: &[f32]| x[..n].iter().fold(true, |ok, &v| ok & plain(v));
    if passes.iter().flatten().all(still) && all_plain(l) && all_plain(r) {
        return;
    }
    let span = |u: usize| u * block..((u + 1) * block).min(n);
    let mut lo = 0;
    for tau in 0..next + units - 1 {
        // Stage position j works on sub-block tau - j, so positions tau - units + 1 ..= tau are live.
        let oldest = (tau + 1).saturating_sub(units);
        while passes.get(lo).is_some_and(|p| p.as_ref().is_some_and(|p| p.last < oldest)) {
            lo += 1;
        }
        let hi = lo + passes[lo..].iter().take_while(|p| p.as_ref().is_some_and(|p| p.first <= tau)).count();
        let active = &mut passes[lo..hi];
        for p in active.iter_mut().flatten() {
            let u = tau - p.first;
            if u < units {
                p.input(u, span(u), l, r);
            }
        }
        let mut jobs: [Job<'_, K>; SUB_BLOCKS] = Default::default();
        let mut count = 0;
        for p in active.iter_mut().flatten() {
            let d = tau - p.first;
            let (s_lo, s_hi) = ((d + 1).saturating_sub(units), d.min(p.stages.saturating_sub(1)));
            if p.stages == 0 || s_lo > s_hi {
                continue;
            }
            // Stage s works on sub-block d - s: down the stages is up the sub-blocks.
            let mut rest = &mut p.x[(d - s_hi) * block..n];
            for (s, z) in (s_lo..=s_hi).rev().zip(p.z[s_lo..=s_hi].iter_mut().rev()) {
                let k = block.min(rest.len());
                let (x, tail) = std::mem::take(&mut rest).split_at_mut(k);
                rest = tail;
                if (p.skip >> (d - s)) & 1 == 0
                    && let Some(job) = jobs.get_mut(count)
                {
                    *job = Job { x, c: &p.c[s], z: Some(z), lanes: p.lanes };
                    count += 1;
                }
            }
        }
        run_batch(&mut jobs[..count]);
        for p in active.iter_mut().flatten() {
            if let Some(u) = tau.checked_sub(p.last).filter(|&u| u < units) {
                p.output(u, span(u), l, r, at);
            }
        }
    }
    for p in passes.iter_mut().flatten() {
        for z in &mut p.z[..p.stages] {
            for k in p.lanes {
                K::finish(&mut z[k]);
            }
        }
    }
}

/// Runs the jobs interleaved; a chunk's last sub-block may be shorter, so longest first and the
/// common length at a time.
fn run_batch<K: Kernel>(jobs: &mut [Job<'_, K>]) {
    if jobs.windows(2).any(|w| w[0].x.len() != w[1].x.len()) {
        jobs.sort_unstable_by_key(|j| std::cmp::Reverse(j.x.len()));
    }
    let mut jobs = jobs;
    while let Some(len) = jobs.last().map(|j| j.x.len()) {
        for group in jobs.chunks_mut(SUB_BLOCKS) {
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
        for j in jobs.iter_mut() {
            j.x = &mut std::mem::take(&mut j.x)[len..];
        }
        let keep = jobs.iter().take_while(|j| !j.x.is_empty()).count();
        jobs = &mut std::mem::take(&mut jobs)[..keep];
    }
}

/// G independent stage recurrences, interleaved sample by sample so their latency chains overlap.
fn run_jobs<K: Kernel, const G: usize>(jobs: &mut [Job<'_, K>]) {
    let Ok(jobs) = <&mut [Job<'_, K>; G]>::try_from(jobs) else { return };
    let len = jobs.iter().map(|j| j.x.len()).min().unwrap_or(0);
    let c = jobs.each_ref().map(|j| *j.c);
    let mut v = jobs.each_ref().map(|j| j.z.as_deref().map_or_else(K::V::default, |z| K::load(z, j.lanes)));
    let mut xs = jobs.each_mut().map(|j| &mut j.x[..len]);
    for t in 0..len {
        for ((x, c), v) in xs.iter_mut().zip(&c).zip(&mut v) {
            x[t] = K::step(x[t], c, v);
        }
    }
    for (j, v) in jobs.iter_mut().zip(v) {
        if let Some(z) = j.z.as_deref_mut() {
            K::store(z, j.lanes, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything a design leaves in a band, as bits.
    fn design_bits(b: &EqBand) -> (Vec<u64>, usize, [u32; 3], i32, bool, String) {
        let c = b.coeffs.iter().chain(&b.dd_coefficients).flatten().map(|x| x.to_bits()).collect();
        let fields = [b.applied_frequency, b.applied_gain, b.applied_q].map(f32::to_bits);
        (c, b.active_stage_count, fields, b.applied_slope, b.coefficients_ready, format!("{:?} {:?}", b.applied_type, b.design_key))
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
