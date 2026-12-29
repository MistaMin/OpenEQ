//! Second to fifth harmonics: a polynomial shaper and a smooth rail limiter. Each lane isolates a
//! range of the signal at 2x, shapes it at 16x and yields only what that added; the added parts are
//! summed, filtered down once and added to the signal, which itself is only delayed.

use super::halfband::{Halfband, LINEAR_LATENCY};
use super::response_model::StereoMode;
use super::smooth::Smoothed;
use openplugin::dsp::{design_kaiser, FirKind};

/// Base samples between control updates.
const CHUNK: usize = 64;
const ENGAGE_RAMP: f64 = 0.015;
const AMOUNT_RAMP: f64 = 0.025;
const DC_HZ: f64 = 3.5;
const OFF: f32 = 1.0e-6;

pub fn any(amounts: &[f32; 4]) -> bool {
    amounts.iter().any(|&a| a > OFF)
}

/// Points of the curve per sample of the doubled rate.
pub(super) const FINE: usize = 8;
/// Samples each point is interpolated from, and samples whose points are averaged into one.
pub(super) const UP: usize = 8;
pub(super) const DOWN: usize = 6;

/// The curve is computed at `FINE` points per sample: products that would fold back into the audio
/// band lie between the samples, and averaging the points removes them before they can.
#[derive(Clone, Default)]
pub(super) struct Grid {
    up: [[f32; FINE]; UP],
    down: [[f32; FINE]; DOWN],
}

impl Grid {
    /// Interpolation and averaging together, in samples of the doubled rate.
    pub(super) const DELAY: usize = (UP + DOWN) / 2 - 1;

    /// Low-passes at half the doubled rate; the attenuations give them the lengths `UP` and `DOWN`.
    /// Frequencies are in units of the doubled rate, so one grid serves every sample rate. Allocates.
    pub(super) fn new() -> Self {
        let taps = |attenuation, gain| {
            let kind = FirKind::LowPass { cutoff_hz: 0.5 };
            let taps = design_kaiser(kind, FINE as f64, attenuation, 0.5625).expect("a valid low-pass");
            let sum: f32 = taps.iter().sum();
            taps.into_iter().map(|t| t * gain / sum).collect::<Vec<_>>()
        };
        let (up, down) = (taps(72.5, FINE as f32), taps(56.4, 1.0));
        debug_assert!(up.len() == UP * FINE + 1 && down.len() == DOWN * FINE + 1);
        Self {
            up: std::array::from_fn(|t| std::array::from_fn(|p| up[(t + 1) * FINE - p])),
            down: std::array::from_fn(|t| std::array::from_fn(|p| down[t * FINE + p])),
        }
    }

    /// The points of one sample, from the newest `UP` samples, oldest first.
    #[inline(always)]
    pub(super) fn points(&self, x: &[f32]) -> [f32; FINE] {
        weigh(&self.up, x.iter().map(|&x| [x; FINE]))
    }

    /// One sample from the points of the newest `DOWN` ones, oldest first.
    #[inline(always)]
    pub(super) fn mean(&self, points: &[[f32; FINE]]) -> f32 {
        weigh(&self.down, points.iter().copied()).iter().sum()
    }
}

/// The dry path is delayed by whole base samples.
const _: () = assert!(Grid::DELAY.is_multiple_of(2));

/// The sum over the rows, column by column.
#[inline(always)]
fn weigh<const N: usize>(taps: &[[f32; FINE]; N], rows: impl Iterator<Item = [f32; FINE]>) -> [f32; FINE] {
    let mut sum = [0.0; FINE];
    for (taps, row) in taps.iter().zip(rows) {
        for ((sum, t), x) in sum.iter_mut().zip(taps).zip(row) {
            *sum += t * x;
        }
    }
    sum
}

/// Curve coefficients of the 2nd to 5th harmonic at amounts 0..1, then the linear part put back.
/// The curves of the 3rd and 5th, x^3 - x and x^5 - x, lower a quiet signal: summed over
/// overlapping bands that would cancel it, so `parallel` lanes put the -x back.
fn coefficients(amounts: [f32; 4], parallel: bool) -> [f32; 5] {
    let [c2, c3, c4, c5] = [0.50 * amounts[0], 0.50 * amounts[1], 0.25 * amounts[2], 0.20 * amounts[3]];
    [c2, c3, c4, c5, if parallel { c3 + c5 } else { 0.0 }]
}

/// The rail limiter, `t / (1 + t^8)^(1/8)`.
#[inline(always)]
fn rail(t: f32) -> f32 {
    let t = t.clamp(-1.0e4, 1.0e4); // t^8 stays finite; the curve is 1 long before
    let t2 = t * t;
    let t4 = t2 * t2;
    t / (1.0 + t4 * t4).sqrt().sqrt().sqrt()
}

/// The shaped and limited value minus the unshaped one. For `parallel` lanes the unshaped one is
/// limited too: a hot signal would otherwise be cut once per lane.
#[inline(always)]
fn added(x: f32, [c2, c3, c4, c5, linear]: [f32; 5], parallel: bool) -> f32 {
    // Beyond full scale the polynomial holds its value at full scale.
    let u = x.clamp(-1.0, 1.0);
    let u2 = u * u;
    let g = u * (u * c2 + (u2 - 1.0) * c3 + u2 * u * c4 + (u2 * u2 - 1.0) * c5 + linear);
    rail(x + g) - if parallel { rail(x) } else { x }
}

/// One range filter: the SDK's `Svf` to the last bit, but open, so that several run side by side.
#[derive(Clone, Copy, Default)]
struct Filter {
    /// a1, a2, a3, then the shares of the input, the band pass and the low pass in the output.
    c: [f64; 6],
    state: [f64; 2],
}

impl Filter {
    fn tune(&mut self, range: Range, rate: f64, frequency: f32, q: f32) {
        let fs = rate as f32 as f64;
        let g = (std::f64::consts::PI * (frequency as f64).clamp(1.0, 0.499 * fs) / fs).tan();
        let q = if range == Range::Around { q } else { std::f32::consts::FRAC_1_SQRT_2 };
        let k = 1.0 / (q as f64).clamp(0.01, 1000.0);
        let [x, band, low] = match range {
            Range::Whole => return,
            Range::Below => [0.0, 0.0, 1.0],
            Range::Above => [1.0, -k, -1.0],
            Range::Around => [0.0, k, 0.0],
        };
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        self.c = [a1, a2, g * a2, x, band, low];
    }
}

/// A filter, the samples it runs over and the gain of its input, undone at its output.
type Job<'a> = (&'a mut Filter, &'a mut [f32], f32);

/// Up to `N` filters in step: one alone waits for its last result at every sample.
#[inline(never)]
fn filter_lines<const N: usize>(jobs: &mut [Option<Job>]) {
    let flush = |v: f64| if v.abs() < 1.0e-30 { 0.0 } else { v };
    let mut block = [[0.0f32; N]; 2 * CHUNK];
    let mut c = [[0.0f64; N]; 6];
    let [mut s1, mut s2] = [[0.0f64; N]; 2];
    let mut scale = [1.0f32; N];
    let mut n = 0;
    for (k, (filter, line, gain)) in jobs.iter().flatten().take(N).enumerate() {
        c.iter_mut().zip(filter.c).for_each(|(to, c)| to[k] = c);
        [s1[k], s2[k]] = filter.state;
        scale[k] = *gain;
        n = line.len().min(2 * CHUNK);
        block.iter_mut().zip(line.iter()).for_each(|(x, &v)| x[k] = v);
    }
    let [a1, a2, a3, m0, m1, m2] = c;
    let rise = scale.map(|s| 1.0 / s);
    for x in &mut block[..n] {
        for k in 0..N {
            let v = x[k] * scale[k];
            let v = if v.is_finite() { v as f64 } else { 0.0 };
            let v3 = v - s2[k];
            let v1 = a1[k] * s1[k] + a2[k] * v3;
            let v2 = s2[k] + a2[k] * s1[k] + a3[k] * v3;
            let y = flush(m0[k] * v + m1[k] * v1 + m2[k] * v2);
            let sane = y.abs() <= f32::MAX as f64;
            s1[k] = if sane { flush(2.0 * v1 - s1[k]) } else { 0.0 };
            s2[k] = if sane { flush(2.0 * v2 - s2[k]) } else { 0.0 };
            x[k] = if sane { y as f32 } else { 0.0 } * rise[k];
        }
    }
    for (k, (filter, line, _)) in jobs.iter_mut().flatten().take(N).enumerate() {
        filter.state = [s1[k], s2[k]];
        line.iter_mut().zip(&block).for_each(|(v, x)| *v = x[k]);
    }
}

/// One channel of the shaper.
#[derive(Clone)]
struct Shaper {
    /// The newest inputs, oldest first, then the chunk's.
    line: Line,
    /// The DC of what it adds.
    dc: f64,
}

type Line = [f32; UP - 1 + 2 * CHUNK];

impl Default for Shaper {
    fn default() -> Self {
        Self { line: [0.0; UP - 1 + 2 * CHUNK], dc: 0.0 }
    }
}

/// The part of the signal a lane takes its harmonics from.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Range {
    #[default]
    Whole,
    Below,
    Above,
    Around,
}

impl Range {
    /// Seconds until the ringing of the range's filter is below -120 dB.
    pub fn tail(self, frequency: f32, q: f32) -> f64 {
        let damping = match self {
            Range::Whole => return 0.0,
            Range::Below | Range::Above => std::f64::consts::FRAC_1_SQRT_2,
            Range::Around => 0.5 / q as f64,
        };
        // Overdamped, the slower of the two poles counts.
        let slowest = damping - (damping * damping - 1.0).max(0.0).sqrt();
        1.0e6f64.ln() / (2.0 * std::f64::consts::PI * frequency as f64 * slowest)
    }
}

#[derive(Clone, Copy)]
pub struct Settings {
    /// 0..1, 2nd to 5th.
    pub amounts: [f32; 4],
    pub range: Range,
    pub frequency: f32,
    /// Used by `Range::Around`.
    pub q: f32,
    pub mode: StereoMode,
    /// Gains of the mode's two signals (Left, Right, Mid and Side have one).
    pub gains: [f32; 2],
}

#[derive(Clone, Default)]
struct Lane {
    /// What the lane runs; a change fades out, then takes over.
    range: Range,
    mode: StereoMode,
    gains: [f32; 2],
    amounts: [Smoothed; 4],
    engage: Smoothed,
    gain: [f32; 2],
    filter: [Filter; 2],
    tuned: Option<(u32, u32)>,
    /// Q when the filters started, and how far it has fallen since (see `process`).
    q_start: f32,
    q_fall: f32,
    shaper: [Shaper; 2],
    /// The chunk's gains and coefficients; None while the lane adds nothing.
    run: Option<Run>,
    /// The filters and shapers missed samples since they last ran.
    stale: bool,
}

/// Up to `lanes` ranges of one mono or stereo signal through one shared 2x up- and downsampler.
#[derive(Default)]
pub struct Harmonics {
    sample_rate: f64,
    /// The lanes add up, so none may lower the signal itself.
    parallel: bool,
    dc_step: f64,
    grid: Grid,
    lanes: Vec<Lane>,
    /// Smoothers start at their targets.
    snap: bool,
    half: [Option<Halfband>; 2],
    over: [Vec<f32>; 2],
    /// What the lanes added, `DOWN - 1` earlier samples first.
    wet: [Vec<[f32; FINE]>; 2],
    added: Vec<f32>,
    delay: [Vec<f32>; 2],
    delay_at: usize,
}

impl Harmonics {
    pub const LATENCY: usize = LINEAR_LATENCY + Grid::DELAY / 2;

    /// Allocates.
    pub fn prepare(&mut self, sample_rate: f64, lanes: usize, parallel: bool) {
        self.parallel = parallel;
        self.grid = Grid::new();
        self.sample_rate = if sample_rate > 0.0 { sample_rate } else { 44100.0 };
        self.dc_step = 1.0 - (-std::f64::consts::PI * DC_HZ / self.sample_rate).exp(); // at 2x
        self.half = [Halfband::linear(self.sample_rate), Halfband::linear(self.sample_rate)];
        self.over = [vec![0.0; 2 * CHUNK], vec![0.0; 2 * CHUNK]];
        self.wet = [vec![[0.0; FINE]; DOWN - 1 + 2 * CHUNK], vec![[0.0; FINE]; DOWN - 1 + 2 * CHUNK]];
        self.added = vec![0.0; CHUNK];
        self.delay = [vec![0.0; Self::LATENCY], vec![0.0; Self::LATENCY]];
        self.lanes = vec![Lane::default(); lanes];
        for l in &mut self.lanes {
            l.amounts.iter_mut().for_each(|a| a.reset(self.sample_rate, AMOUNT_RAMP));
            l.engage.reset(self.sample_rate, ENGAGE_RAMP);
        }
        self.reset();
    }

    /// Forgets the signal; the next block starts at its settings, without a fade.
    pub fn reset(&mut self) {
        self.half.iter_mut().flatten().for_each(Halfband::reset);
        self.wet.iter_mut().for_each(|w| w.fill([0.0; FINE]));
        self.delay.iter_mut().for_each(|d| d.fill(0.0));
        self.delay_at = 0;
        self.lanes.iter_mut().for_each(|l| l.stale = true);
        self.snap = true;
    }

    /// Seconds until the DC blocker's decay is below -120 dB.
    pub fn dc_tail() -> f64 {
        1.0e6f64.ln() / (2.0 * std::f64::consts::PI * DC_HZ)
    }

    /// Delays the channels by `LATENCY` and adds each lane's harmonics.
    pub fn process(&mut self, left: &mut [f32], mut right: Option<&mut [f32]>, settings: &[Settings]) {
        let [Some(half_l), Some(half_r)] = &mut self.half else { return };
        let stereo = right.is_some();
        for at in (0..left.len()).step_by(CHUNK) {
            let n = CHUNK.min(left.len() - at);
            let l = &mut left[at..at + n];
            let r = right.as_deref_mut().map(|r| &mut r[at..at + n]);
            half_l.upsample_2x(l, &mut self.over[0]);
            if let Some(r) = &r {
                half_r.upsample_2x(r, &mut self.over[1]);
            }
            let new = DOWN - 1..DOWN - 1 + 2 * n;
            self.wet.iter_mut().for_each(|w| w[new.clone()].fill([0.0; FINE]));
            let [over_l, over_r] = &self.over;
            let [wet_l, wet_r] = &mut self.wet;
            for (lane, s) in self.lanes.iter_mut().zip(settings) {
                lane.run = lane.update(s, stereo, 2.0 * self.sample_rate, n, self.snap, self.parallel);
                if lane.run.is_some() {
                    lane.listen(&over_l[..2 * n], &over_r[..2 * n]);
                }
            }
            let mut ringing = self.lanes.iter_mut().filter(|l| l.run.is_some() && l.range != Range::Whole).flat_map(|l| {
                // The band pass scales its output by 1 / Q, a jump for each step of Q: its input takes the step.
                let (count, fall) = (signals(l.mode), l.q_fall);
                l.filter.iter_mut().zip(&mut l.shaper).take(count).map(move |(f, s)| (f, &mut s.line[UP - 1..UP - 1 + 2 * n], fall))
            });
            loop {
                let mut jobs: [Option<Job>; 8] = std::array::from_fn(|_| ringing.next());
                match jobs.iter().flatten().count() {
                    0 => break,
                    1..=2 => filter_lines::<2>(&mut jobs),
                    3..=4 => filter_lines::<4>(&mut jobs),
                    _ => filter_lines::<8>(&mut jobs),
                }
            }
            for lane in self.lanes.iter_mut().take(settings.len()) {
                if let Some(run) = lane.run {
                    lane.shape(run, [&mut wet_l[new.clone()], &mut wet_r[new.clone()]], &self.grid, self.dc_step);
                }
            }
            self.snap = false;
            let from = self.delay_at;
            let channels = [&mut *half_l, &mut *half_r].into_iter().zip(&mut self.over).zip(&mut self.wet).zip(&mut self.delay);
            for (x, (((half, over), wet), delay)) in [Some(l), r].into_iter().zip(channels) {
                let Some(x) = x else { continue };
                for (y, points) in over[..2 * n].iter_mut().zip(wet.windows(DOWN)) {
                    *y = self.grid.mean(points);
                }
                wet.copy_within(2 * n..2 * n + DOWN - 1, 0);
                half.downsample_2x(&over[..2 * n], &mut self.added[..n]);
                self.delay_at = from;
                for (x, a) in x.iter_mut().zip(&self.added) {
                    std::mem::swap(x, &mut delay[self.delay_at]);
                    *x += a;
                    self.delay_at = if self.delay_at + 1 == Self::LATENCY { 0 } else { self.delay_at + 1 };
                }
            }
        }
    }
}

/// Start values and steps per oversampled sample of one chunk.
#[derive(Clone, Copy)]
struct Run {
    coefficients: [f32; 5],
    coefficient_step: [f32; 5],
    gain: [f32; 2],
    gain_step: [f32; 2],
    parallel: bool,
}

impl Lane {
    /// Moves the smoothers over `n` base samples; None when the lane adds nothing in them.
    fn update(&mut self, s: &Settings, stereo: bool, rate: f64, n: usize, snap: bool, parallel: bool) -> Option<Run> {
        let on = any(&s.amounts);
        let idle = snap || (!self.engage.is_smoothing() && self.engage.current() == 0.0);
        if idle && !on {
            self.engage.set_current_and_target(0.0);
            self.gain = [0.0; 2];
            self.stale = true;
            return None;
        }
        let mode = if stereo { s.mode } else { StereoMode::Left };
        if idle {
            if self.range != s.range {
                self.tuned = None;
            }
            self.range = s.range;
            self.mode = mode;
            self.stale = true;
            for (a, &v) in self.amounts.iter_mut().zip(&s.amounts) {
                a.set_current_and_target(v);
            }
            if snap {
                self.engage.set_current_and_target(1.0);
            }
        }
        let same = self.range == s.range && self.mode == mode;
        self.engage.set_target(if on && same { 1.0 } else { 0.0 });
        if same {
            self.gains = s.gains;
        }
        if on && same {
            for (a, &v) in self.amounts.iter_mut().zip(&s.amounts) {
                a.set_target(v);
            }
        } // else they hold while the lane fades out
        let start = coefficients(self.amounts.map(|a| a.current()), parallel);
        self.amounts.iter_mut().for_each(|a| _ = a.skip(n as i32));
        let end = coefficients(self.amounts.map(|a| a.current()), parallel);
        let engage = self.engage.skip(n as i32);
        let to = self.gains.map(|g| g * engage);
        let from = std::mem::replace(&mut self.gain, to);
        let gain = if snap { to } else { from };
        if gain == [0.0; 2] && to == [0.0; 2] {
            self.stale = true;
            return None;
        }
        if std::mem::take(&mut self.stale) {
            self.shaper = Default::default();
            self.filter.iter_mut().for_each(|f| f.state = [0.0; 2]);
            (self.tuned, self.q_fall) = (None, 1.0);
        }
        let key = (s.frequency.to_bits(), s.q.to_bits());
        if same && self.tuned != Some(key) {
            if self.tuned.replace(key).is_none() {
                self.q_start = s.q;
            }
            if self.range == Range::Around {
                self.q_fall = self.q_start / s.q;
            }
            self.filter.iter_mut().for_each(|f| f.tune(self.range, rate, s.frequency, s.q));
        }
        let steps = 2.0 * n as f32;
        Some(Run {
            coefficients: start,
            coefficient_step: std::array::from_fn(|i| (end[i] - start[i]) / steps),
            gain,
            gain_step: std::array::from_fn(|i| (to[i] - gain[i]) / steps),
            parallel,
        })
    }

    /// Puts the chunk of the mode's signals behind the inputs its shapers remember.
    fn listen(&mut self, xl: &[f32], xr: &[f32]) {
        let [a, b] = &mut self.shaper;
        fn put(to: &mut Shaper, x: impl Iterator<Item = f32>) {
            to.line[UP - 1..].iter_mut().zip(x).for_each(|(to, x)| *to = x);
        }
        let mid = || xl.iter().zip(xr).map(|(l, r)| 0.5 * (l + r));
        let side = || xl.iter().zip(xr).map(|(l, r)| 0.5 * (l - r));
        match self.mode {
            StereoMode::Left => put(a, xl.iter().copied()),
            StereoMode::Right => put(a, xr.iter().copied()),
            StereoMode::Mid => put(a, mid()),
            StereoMode::Side => put(a, side()),
            StereoMode::Stereo => {
                put(a, xl.iter().copied());
                put(b, xr.iter().copied());
            }
            StereoMode::MidSide => {
                put(a, mid());
                put(b, side());
            }
        }
    }

    /// Shapes the lane's signals and adds what that added to the outputs.
    fn shape(&mut self, run: Run, [yl, yr]: [&mut [[f32; FINE]]; 2], grid: &Grid, dc_step: f64) {
        let [a, b] = &mut self.shaper;
        let mix = |to: &mut [f32; FINE], d: [f32; FINE], sign: f32| to.iter_mut().zip(d).for_each(|(y, d)| *y += sign * d);
        let n = yl.len();
        match self.mode {
            StereoMode::Left => a.shape(0, &run, n, grid, dc_step, |i, d| mix(&mut yl[i], d, 1.0)),
            StereoMode::Right => a.shape(0, &run, n, grid, dc_step, |i, d| mix(&mut yr[i], d, 1.0)),
            StereoMode::Stereo => {
                a.shape(0, &run, n, grid, dc_step, |i, d| mix(&mut yl[i], d, 1.0));
                b.shape(1, &run, n, grid, dc_step, |i, d| mix(&mut yr[i], d, 1.0));
            }
            StereoMode::Mid | StereoMode::Side | StereoMode::MidSide => {
                if self.mode != StereoMode::Side {
                    a.shape(0, &run, n, grid, dc_step, |i, d| {
                        mix(&mut yl[i], d, 1.0);
                        mix(&mut yr[i], d, 1.0);
                    });
                }
                if self.mode != StereoMode::Mid {
                    let (k, side) = if self.mode == StereoMode::Side { (0, a) } else { (1, b) };
                    side.shape(k, &run, n, grid, dc_step, |i, d| {
                        mix(&mut yl[i], d, 1.0);
                        mix(&mut yr[i], d, -1.0);
                    });
                }
            }
        }
    }
}

/// How many signals a stereo mode has.
fn signals(mode: StereoMode) -> usize {
    1 + usize::from(matches!(mode, StereoMode::Stereo | StereoMode::MidSide))
}

impl Shaper {
    /// Shapes the `n` new samples of the line with the lane's gain `k`, hands on what the shaping
    /// added, and keeps the newest inputs for the next chunk.
    #[inline(always)]
    fn shape(&mut self, k: usize, run: &Run, n: usize, grid: &Grid, dc_step: f64, add: impl FnMut(usize, [f32; FINE])) {
        // Two loops: in a shared one the main output paid for the bands' second limiter.
        if run.parallel {
            self.shape_as::<true>(k, run, n, grid, dc_step, add)
        } else {
            self.shape_as::<false>(k, run, n, grid, dc_step, add)
        }
    }

    #[inline(always)]
    fn shape_as<const PARALLEL: bool>(&mut self, k: usize, run: &Run, n: usize, grid: &Grid, dc_step: f64, mut add: impl FnMut(usize, [f32; FINE])) {
        let moving = run.coefficient_step != [0.0; 5];
        // Locals, so the loop keeps them in registers.
        let (mut c, mut gain, mut dc) = (run.coefficients, run.gain[k], self.dc);
        // In a loop of its own: the next one needs the registers.
        let mut points = [[0.0; FINE]; 2 * CHUNK];
        points.iter_mut().zip(self.line[..UP - 1 + n].windows(UP)).for_each(|(p, x)| *p = grid.points(x));
        for (i, &(mut d)) in points[..n].iter().enumerate() {
            if moving {
                for (c, step) in c.iter_mut().zip(run.coefficient_step) {
                    *c += step;
                }
            }
            gain += run.gain_step[k];
            for d in &mut d {
                *d = added(*d, c, PARALLEL);
            }
            let mean = d.iter().sum::<f32>() / FINE as f32;
            let blocked = dc as f32;
            dc += dc_step * (mean as f64 - dc);
            for d in &mut d {
                *d = gain * (*d - blocked);
            }
            add(i, d);
        }
        self.line.copy_within(n..n + UP - 1, 0);
        self.dc = if dc.is_finite() { dc } else { 0.0 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    /// Rendered with the shaper this one is ported from, at 96 kHz: 0.8 sin(997 Hz) + 0.45
    /// sin(6100 Hz), samples 37, 437, 837 and so on.
    const ORIGINAL: [([f32; 4], [f32; 10]); 6] = [
        ([1.0, 0.0, 0.0, 0.0], [0.90658206, -0.47158015, -0.28939655, -0.5865402, 0.020575047, 0.8440193, 0.3901096, 0.748876, -0.6305757, -0.40979016]),
        ([0.0, 1.0, 0.0, 0.0], [0.8147116, -0.43457368, -0.19789937, -0.7743982, 0.027530454, 0.7532395, 0.2118363, 0.4467065, -0.8146978, -0.3783473]),
        ([0.0, 0.0, 1.0, 0.0], [0.8856016, -0.6122957, -0.340617, -0.7873318, 0.044070184, 0.84420544, 0.368759, 0.64749956, -0.8104303, -0.51073974]),
        ([0.0, 0.0, 0.0, 1.0], [0.811108, -0.53174126, -0.2734666, -0.82384306, 0.04452388, 0.75981987, 0.30527753, 0.5220388, -0.85811156, -0.43859488]),
        ([0.35, 0.6, 0.2, 0.8], [0.87242526, -0.36297536, -0.18512756, -0.62161374, 0.014274515, 0.8026127, 0.21864653, 0.49160695, -0.66985285, -0.32608888]),
        ([1.0, 1.0, 1.0, 1.0], [0.86387223, -0.12175035, -0.08599183, -0.22787552, -0.035467103, 0.74427927, 0.1271863, 0.5110629, -0.29166946, -0.1694507]),
    ];

    #[test]
    fn the_filters_side_by_side_are_the_sdks_to_the_last_bit() {
        use openplugin::dsp::{Svf, SvfMode};
        let mut seed = 1u64;
        let mut random = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 40) as f32 / (1u64 << 24) as f32
        };
        for count in 1..=8 {
            let mut ours = [Filter::default(); 8];
            let mut theirs: [Svf; 8] = std::array::from_fn(|_| Svf::new());
            for chunk in 0..200 {
                let n = 1 + (random() * 127.0) as usize;
                let mut lines = [[0.0f32; 2 * CHUNK]; 8];
                let mut want = lines;
                let mut scale = [1.0; 8];
                for k in 0..count {
                    if chunk % 7 == 0 {
                        let (range, mode) = [(Range::Below, SvfMode::LowPass), (Range::Above, SvfMode::HighPass), (Range::Around, SvfMode::BandPass)][(random() * 3.0) as usize];
                        let (rate, f, q) = (88200.0 + 300000.0 * random(), 20.0 * 1000f32.powf(random()), 0.025 * 1600f32.powf(random()));
                        ours[k].tune(range, rate as f64, f, q);
                        theirs[k].configure(mode, rate, f, if range == Range::Around { q } else { std::f32::consts::FRAC_1_SQRT_2 }, 0.0);
                    }
                    scale[k] = 0.1 + 3.0 * random();
                    let level = [1.0, 0.0, 1.0e-20, f32::MAX][if chunk % 5 == 0 { (random() * 4.0) as usize } else { 0 }];
                    for (x, y) in lines[k][..n].iter_mut().zip(&mut want[k]) {
                        *x = if random() < 0.002 { [f32::NAN, f32::INFINITY][(random() * 2.0) as usize] } else { level * (2.0 * random() - 1.0) };
                        *y = theirs[k].process_sample(*x * scale[k]) * (1.0 / scale[k]);
                    }
                }
                let mut jobs: [Option<Job>; 8] = [const { None }; 8];
                for (((job, f), line), scale) in jobs.iter_mut().zip(&mut ours).zip(&mut lines).zip(scale).take(count) {
                    *job = Some((f, &mut line[..n], scale));
                }
                match count {
                    1..=2 => filter_lines::<2>(&mut jobs),
                    3..=4 => filter_lines::<4>(&mut jobs),
                    _ => filter_lines::<8>(&mut jobs),
                }
                assert_eq!(lines.map(|l| l.map(f32::to_bits)), want.map(|l| l.map(f32::to_bits)), "{count} filters, chunk {chunk}");
            }
        }
    }

    /// What a lane on the whole signal adds to `x`, given at the lanes' rate and returned in line
    /// with it, `Grid::DELAY` samples shorter.
    fn stage(x: &[f64], amounts: [f32; 4], parallel: bool, rate: f64) -> Vec<f64> {
        let grid = Grid::new();
        let run = Run { coefficients: coefficients(amounts, parallel), coefficient_step: [0.0; 5], gain: [1.0; 2], gain_step: [0.0; 2], parallel };
        let dc_step = 1.0 - (-TAU * DC_HZ / rate).exp();
        let mut shaper = Shaper::default();
        let mut points = vec![[0.0; FINE]; DOWN - 1];
        for x in x.chunks(2 * CHUNK) {
            shaper.line[UP - 1..].iter_mut().zip(x).for_each(|(to, &x)| *to = x as f32);
            shaper.shape(0, &run, x.len(), &grid, dc_step, |_, d| points.push(d));
        }
        points.windows(DOWN).skip(Grid::DELAY).map(|p| grid.mean(p) as f64).collect()
    }

    /// The curve by its definition: the polynomial of the clamped signal, then the limiter.
    fn shaped(x: f64, a: [f64; 4], parallel: bool) -> f64 {
        let u = x.clamp(-1.0, 1.0);
        let quiet = if parallel { 0.0 } else { u };
        x + 0.5 * a[0] * u.powi(2) + 0.5 * a[1] * (u.powi(3) - quiet) + 0.25 * a[2] * u.powi(4) + 0.2 * a[3] * (u.powi(5) - quiet)
    }

    fn limited(x: f64) -> f64 {
        x / (1.0 + x.powi(8)).powf(0.125)
    }

    fn curve(x: f64, amounts: [f64; 4], parallel: bool) -> f64 {
        limited(shaped(x, amounts, parallel)) - if parallel { limited(x) } else { x }
    }

    /// The original's anti-aliasing: what `f` adds to a line of `slope`, averaged over the step from
    /// the previous sample, or over its two ends where that average is not between their values.
    fn averaged(x: &[f64], slope: f64, f: impl Fn(f64) -> f64) -> Vec<f64> {
        let r = |t: f64| f(t) - slope * t;
        let step = |x1: f64, x: f64| {
            // Simpson's rule, fine enough for the corners of the curve at full scale.
            let part = |k: usize| r(x1 + (x - x1) * k as f64 / 256.0) * [1.0, 4.0, 2.0][if k.is_multiple_of(256) { 0 } else { 2 - k % 2 }];
            let mean = (0..=256).map(part).sum::<f64>() / 768.0;
            let (lo, hi) = (r(x).min(r(x1)), r(x).max(r(x1)));
            let tol = hi - lo + 1.0e-6 * (1.0 + r(x).abs());
            slope * x + if mean >= lo - tol && mean <= hi + tol { mean } else { 0.5 * (r(x) + r(x1)) }
        };
        (0..x.len()).map(|i| if i == 0 { f(x[0]) } else { step(x[i - 1], x[i]) }).collect()
    }

    /// The curve is the original's: by its definition, with the original's averaging, it gives the
    /// original's samples, and the engine's curve is that definition.
    #[test]
    fn h3_the_curve_is_the_originals() {
        let pole = (-TAU * DC_HZ / 96000.0).exp();
        let mut worst = 0.0f64;
        for (amounts, want) in ORIGINAL {
            let a = amounts.map(f64::from);
            for (parallel, x) in [false, true].into_iter().flat_map(|p| (-3000..=3000).map(move |i| (p, i as f32 / 1000.0))) {
                let off = added(x, coefficients(amounts, parallel), parallel) as f64 - curve(x as f64, a, parallel);
                assert!(off.abs() < 1.0e-6, "{x}, amounts {amounts:?}, parallel {parallel}: {off} off");
            }
            let x: Vec<f64> = (0..4000)
                .map(|i| i as f64 / 96000.0)
                .map(|t| (0.8 * (TAU * 997.0 * t).sin() + 0.45 * (TAU * 6100.0 * t).sin()) as f32 as f64)
                .collect();
            let shaped = averaged(&x, 1.0 - 0.5 * a[1] - 0.2 * a[3], |t| shaped(t, a, false));
            let (mut x1, mut y) = (0.0, 0.0);
            for (i, x) in averaged(&shaped, 1.0, limited).into_iter().enumerate() {
                y = x - x1 + pole * y;
                x1 = x;
                if i % 400 == 37 {
                    worst = worst.max((y - want[i / 400] as f64).abs());
                }
            }
        }
        println!("largest difference from the original: {worst:.2e}");
        // The original's DC blocker is 32-bit: its rounding alone is worth 4.7e-6 (-107 dB) here.
        assert!(worst < 5.0e-6, "{worst}");
    }

    /// One period, 0.1 s, as amplitudes of the multiples of 10 Hz.
    fn spectrum(x: impl IntoIterator<Item = f64>) -> Vec<f64> {
        let mut y: Vec<_> = x.into_iter().map(|v| rustfft::num_complex::Complex::new(v, 0.0)).collect();
        let n = y.len();
        rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut y);
        y.iter().map(|v| 2.0 * v.norm() / n as f64).collect()
    }

    /// What is heard of the curve at 2x is what it gives at 16x without any anti-aliasing: the
    /// harmonics of a low and a high tone, and the difference tone of two high ones.
    #[test]
    fn h3_the_stage_changes_nothing_of_the_curves_own_sound() {
        let sines = |tones: &[(f64, f64)], rate: f64, n: usize| -> Vec<f64> { (0..n).map(|i| tones.iter().map(|(f, a)| a * (TAU * f * i as f64 / rate).sin()).sum()).collect() };
        let mut worst = 0.0f64;
        for parallel in [false, true] {
            for amount in [0.3, 1.0] {
                for level in [0.02, 0.25, 0.5, 1.0, 2.0] {
                    for (tones, heard) in [(vec![(1000.0, level)], vec![100, 200, 300, 400, 500]), (vec![(9000.0, level)], vec![900, 1800]), (vec![(19000.0, 0.5 * level), (20000.0, 0.5 * level)], vec![100, 1800, 1900, 2000])] {
                        let x = sines(&tones, 96000.0, 9 * 9600 + Grid::DELAY); // the DC blocker settles
                        let got = spectrum(x.iter().zip(stage(&x, [amount; 4], parallel, 96000.0)).skip(8 * 9600).map(|(x, a)| x + a));
                        let want = spectrum(sines(&tones, 768000.0, 76800).into_iter().map(|x| x + curve(x, [amount as f64; 4], parallel)));
                        for b in heard {
                            // 0.05 dB, and 80 dB under the tone where a harmonic passes through zero on its way up.
                            let share = (got[b] - want[b]).abs() / (0.0058 * want[b] + 1.0e-4 * level);
                            worst = worst.max(share);
                            assert!(share < 1.0, "{} Hz of {tones:?}, amounts {amount}, parallel {parallel}: {} instead of {}", 10 * b, got[b], want[b]);
                        }
                    }
                }
            }
        }
        println!("largest difference from a clean 16x render: {worst:.2} of the limit");
    }

    /// The strongest component below 20 kHz that is no harmonic, dB under the tone, for a sine
    /// through `shape` at `factor` times 48 kHz, read at that rate, as ideal filters would leave it.
    fn alias(freq: usize, amplitude: f64, factor: usize, shape: impl Fn(&[f64]) -> Vec<f64>) -> f64 {
        let n = 4800 * factor;
        let x: Vec<_> = (0..7 * n + Grid::DELAY).map(|i| amplitude * (TAU * freq as f64 * i as f64 / (48000.0 * factor as f64)).sin()).collect();
        let y = spectrum(shape(&x)[6 * n..7 * n].iter().copied()); // the DC blocker settles first
        20.0 * ((2..2000).filter(|b| b * 10 % freq != 0).map(|b| y[b]).fold(0.0, f64::max) / y[freq / 10]).log10()
    }

    /// The measurement the factor of 2 was chosen from.
    #[test]
    fn h10_each_doubling_of_the_rate_lowers_the_aliasing() {
        let loud = ("all amounts 100 %, -1 dBFS", 1.0, 0.89);
        let quiet = ("all amounts 30 %, -12 dBFS", 0.3, 0.25);
        for (parallel, (title, amount, level), limit) in [(false, loud, -75.0), (false, quiet, -125.0), (true, loud, -80.0), (true, quiet, -125.0)] {
            let curve = if parallel { "band" } else { "main output" };
            println!("strongest alias below 20 kHz, dB under the tone, {curve}, {title}\n   tone      1x      2x      4x   Drive 1.0 (2x, no ADAA)");
            let mut worst = [f64::MIN; 3];
            for freq in (5010..20000).step_by(1000) {
                let row = [1usize, 2, 4].map(|factor| {
                    alias(freq, level, factor, |x| x.iter().zip(stage(x, [amount; 4], parallel, 48000.0 * factor as f64)).map(|(x, a)| x + a).collect())
                });
                let drive = alias(freq, level, 2, |x| x.iter().map(|x| (9.0 * x).tanh() / 9.0).collect());
                println!("{freq:>6} {:>7.1} {:>7.1} {:>7.1} {drive:>7.1}", row[0], row[1], row[2]);
                worst = std::array::from_fn(|k| worst[k].max(row[k]));
            }
            println!(" worst {:>7.1} {:>7.1} {:>7.1}", worst[0], worst[1], worst[2]);
            assert!(worst[1] < worst[0] - 15.0 && worst[2] < worst[1] - 10.0, "{worst:?}");
            assert!(worst[1] < limit, "{worst:?}");
        }
    }
}
