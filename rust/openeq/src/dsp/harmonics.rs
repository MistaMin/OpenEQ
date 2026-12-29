//! Second to fifth harmonics: a polynomial shaper with first-order antiderivative anti-aliasing and
//! a smooth rail limiter, run at 2x. Each lane isolates a range of the signal, shapes it and yields
//! only what that added; the added parts are summed, filtered down once and added to the signal,
//! which itself is only delayed.

use super::halfband::{Halfband, LINEAR_LATENCY};
use super::response_model::StereoMode;
use super::smooth::Smoothed;
use openplugin::dsp::{Svf, SvfMode};
use std::sync::OnceLock;

/// Base samples between control updates.
const CHUNK: usize = 64;
const ENGAGE_RAMP: f64 = 0.015;
const AMOUNT_RAMP: f64 = 0.025;
const DC_HZ: f64 = 3.5;
const OFF: f32 = 1.0e-6;

pub fn any(amounts: &[f32; 4]) -> bool {
    amounts.iter().any(|&a| a > OFF)
}

/// The rail limiter's curve `t / (1 + |t|^8)^(1/8)` and its integral, tabulated from 0 to 8.
struct Rail {
    value: [f64; Self::SIZE + 1],
    integral: [f64; Self::SIZE + 1],
}

impl Rail {
    const SIZE: usize = 4096;
    const MAX: f64 = 8.0;
    const STEP: f64 = Self::MAX / Self::SIZE as f64;

    #[inline(always)]
    fn at(t: f64) -> f64 {
        let t = t.clamp(-1.0e30, 1.0e30); // t^8 stays finite
        let t2 = t * t;
        let t4 = t2 * t2;
        t / (1.0 + t4 * t4).sqrt().sqrt().sqrt()
    }

    /// Built once, by `Harmonics::prepare`.
    fn table() -> &'static Rail {
        static TABLE: OnceLock<Box<Rail>> = OnceLock::new();
        TABLE.get_or_init(|| {
            let mut t = Box::new(Rail { value: [0.0; Self::SIZE + 1], integral: [0.0; Self::SIZE + 1] });
            const SUB: usize = 16;
            let h = Self::STEP / SUB as f64;
            for i in 0..=Self::SIZE {
                t.value[i] = Self::at(i as f64 * Self::STEP);
                if i > 0 {
                    let simpson = |a: f64| h / 6.0 * (Self::at(a) + 4.0 * Self::at(a + 0.5 * h) + Self::at(a + h));
                    let cell: f64 = (0..SUB).map(|k| simpson((i - 1) as f64 * Self::STEP + k as f64 * h)).sum();
                    t.integral[i] = t.integral[i - 1] + cell;
                }
            }
            t
        })
    }

    /// Cubic Hermite between the table's points; beyond them the curve is 1.
    #[inline(always)]
    fn integral(&self, t: f64) -> f64 {
        let t = t.abs();
        if t >= Self::MAX {
            return self.integral[Self::SIZE] + (t - Self::MAX);
        }
        let p = t / Self::STEP;
        let i = (p as usize).min(Self::SIZE - 1);
        let u = p - i as f64;
        let (g0, g1) = (self.integral[i], self.integral[i + 1]);
        let (d0, d1) = (self.value[i] * Self::STEP, self.value[i + 1] * Self::STEP);
        let (u2, u3) = (u * u, u * u * u);
        g0 + (3.0 * u2 - 2.0 * u3) * (g1 - g0) + (u3 - 2.0 * u2 + u) * d0 + (u3 - u2) * d1
    }
}

/// First-order antiderivative anti-aliasing of what a curve adds to its linear part.
#[derive(Clone, Copy, Default)]
struct Residual {
    x1: f64,
    fr1: f64,
    r1: f64,
    primed: bool,
}

impl Residual {
    /// `f` and `big_f`: the curve and its antiderivative at `x`; `slope`: its linear part.
    #[inline(always)]
    fn step(&mut self, x: f64, f: f64, big_f: f64, slope: f64) -> f64 {
        let lin = slope * x;
        let r = f - lin;
        let fr = big_f - 0.5 * slope * x * x;
        let Self { x1, fr1, r1, primed } = std::mem::replace(self, Self { x1: x, fr1: fr, r1: r, primed: true });
        if !primed {
            return f;
        }
        let dx = x - x1;
        let mut mean = 0.5 * (r + r1);
        if dx.abs() > 1.0e-5 * x.abs().max(x1.abs()).max(1.0) {
            let divided = (fr - fr1) / dx;
            let (lo, hi) = (r.min(r1), r.max(r1));
            let tol = (hi - lo) + 1.0e-6 * (1.0 + r.abs());
            // A mean this far from both values can only be rounding.
            if divided >= lo - tol && divided <= hi + tol {
                mean = divided;
            }
        }
        lin + mean
    }
}

/// One channel of the shaper.
#[derive(Clone, Copy, Default)]
struct Shaper {
    curve: Residual,
    limiter: Residual,
    /// The same limiter on the unshaped signal.
    unshaped: Residual,
    dc_x1: f64,
    dc_y1: f64,
}

impl Shaper {
    /// Curve coefficients of the 2nd to 5th harmonic at amounts 0..1, then the linear part put back.
    /// The curves of the 3rd and 5th, x^3 - x and x^5 - x, lower a quiet signal: summed over
    /// overlapping bands that would cancel it, so `parallel` lanes put the -x back.
    fn coefficients(amounts: [f32; 4], parallel: bool) -> [f64; 5] {
        let [c2, c3, c4, c5] = [0.50 * amounts[0] as f64, 0.50 * amounts[1] as f64, 0.25 * amounts[2] as f64, 0.20 * amounts[3] as f64];
        [c2, c3, c4, c5, if parallel { c3 + c5 } else { 0.0 }]
    }

    /// What the polynomial adds at `x`, and the antiderivative of that.
    #[inline(always)]
    fn added(x: f64, [c2, c3, c4, c5, linear]: [f64; 5]) -> (f64, f64) {
        // Beyond full scale the added part holds its value at full scale.
        let u = x.clamp(-1.0, 1.0);
        let u2 = u * u;
        let g = u * (u * c2 + (u2 - 1.0) * c3 + u2 * u * c4 + (u2 * u2 - 1.0) * c5 + linear);
        let big_g = u2 * (u * c2 / 3.0 + (0.25 * u2 - 0.5) * c3 + u2 * u * c4 / 5.0 + (u2 * u2 / 6.0 - 0.5) * c5 + 0.5 * linear) + (c2 + c4 + linear * u) * (x - u);
        (g, big_g)
    }

    /// Puts the previous sample on the curve of `c`: while the amounts move, the two
    /// antiderivatives of a step must belong to one curve.
    #[inline(always)]
    fn follow(&mut self, c: [f64; 5]) {
        let x = self.curve.x1;
        let (g, big_g) = Self::added(x, c);
        let slope = c[4] - c[1] - c[3];
        self.curve.r1 = g - slope * x;
        self.curve.fr1 = big_g - 0.5 * slope * x * x;
    }

    /// The shaped and limited sample minus the unshaped one, without DC. For `parallel` lanes the
    /// unshaped one is limited too: a hot signal would otherwise be cut once per lane.
    #[inline(always)]
    fn difference(&mut self, x: f64, c: [f64; 5], parallel: bool, rail: &Rail, dc_pole: f64) -> f64 {
        let (g, big_g) = Self::added(x, c);
        let shaped = self.curve.step(x, x + g, 0.5 * x * x + big_g, 1.0 + c[4] - c[1] - c[3]);
        let limited = self.limiter.step(shaped, Rail::at(shaped), rail.integral(shaped), 1.0);
        let unshaped = if parallel { self.unshaped.step(x, Rail::at(x), rail.integral(x), 1.0) } else { x };
        let d = limited - unshaped;
        self.dc_y1 = d - self.dc_x1 + dc_pole * self.dc_y1;
        self.dc_x1 = d;
        self.dc_y1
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
    filter: [Svf; 2],
    tuned: Option<(u32, u32)>,
    /// How far Q has fallen since the filters started (see `signal`).
    q_fall: f32,
    shaper: [Shaper; 2],
    /// The filters and shapers missed samples since they last ran.
    stale: bool,
}

/// Up to `lanes` ranges of one mono or stereo signal through one shared 2x up- and downsampler.
#[derive(Default)]
pub struct Harmonics {
    sample_rate: f64,
    /// The lanes add up, so none may lower the signal itself.
    parallel: bool,
    dc_pole: f64,
    lanes: Vec<Lane>,
    /// Smoothers start at their targets.
    snap: bool,
    half: [Option<Halfband>; 2],
    over: [Vec<f32>; 2],
    wet: [Vec<f32>; 2],
    added: Vec<f32>,
    delay: [Vec<f32>; 2],
    delay_at: usize,
}

impl Harmonics {
    pub const LATENCY: usize = LINEAR_LATENCY;

    /// Allocates.
    pub fn prepare(&mut self, sample_rate: f64, lanes: usize, parallel: bool) {
        self.parallel = parallel;
        Rail::table();
        self.sample_rate = if sample_rate > 0.0 { sample_rate } else { 44100.0 };
        self.dc_pole = (-std::f64::consts::PI * DC_HZ / self.sample_rate).exp(); // at 2x
        self.half = [Halfband::linear(self.sample_rate), Halfband::linear(self.sample_rate)];
        for b in self.over.iter_mut().chain(&mut self.wet) {
            *b = vec![0.0; 2 * CHUNK];
        }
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
        self.delay.iter_mut().for_each(|d| d.fill(0.0));
        self.delay_at = 0;
        self.lanes.iter_mut().for_each(|l| l.stale = true);
        self.snap = true;
    }

    /// Samples until the DC blocker's decay is below -120 dB.
    pub fn tail_samples(&self) -> usize {
        (1.0e6f64.ln() * self.sample_rate / (2.0 * std::f64::consts::PI * DC_HZ)).ceil() as usize
    }

    /// Delays the channels by `LATENCY` and adds each lane's harmonics.
    pub fn process(&mut self, left: &mut [f32], mut right: Option<&mut [f32]>, settings: &[Settings]) {
        let [Some(half_l), Some(half_r)] = &mut self.half else { return };
        let rail = Rail::table();
        let stereo = right.is_some();
        for at in (0..left.len()).step_by(CHUNK) {
            let n = CHUNK.min(left.len() - at);
            let l = &mut left[at..at + n];
            let r = right.as_deref_mut().map(|r| &mut r[at..at + n]);
            half_l.upsample_2x(l, &mut self.over[0]);
            if let Some(r) = &r {
                half_r.upsample_2x(r, &mut self.over[1]);
            }
            self.wet.iter_mut().for_each(|w| w[..2 * n].fill(0.0));
            let [over_l, over_r] = &self.over;
            let [wet_l, wet_r] = &mut self.wet;
            for (lane, s) in self.lanes.iter_mut().zip(settings) {
                if let Some(run) = lane.update(s, stereo, 2.0 * self.sample_rate, n, self.snap, self.parallel) {
                    lane.run(run, [&over_l[..2 * n], &over_r[..2 * n]], [&mut wet_l[..2 * n], &mut wet_r[..2 * n]], rail, self.dc_pole);
                }
            }
            self.snap = false;
            let from = self.delay_at;
            for (((x, half), wet), delay) in [Some(l), r].into_iter().zip([&mut *half_l, &mut *half_r]).zip(&self.wet).zip(&mut self.delay) {
                let Some(x) = x else { continue };
                half.downsample_2x(&wet[..2 * n], &mut self.added[..n]);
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
struct Run {
    coefficients: [f64; 5],
    coefficient_step: [f64; 5],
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
                self.filter = [Svf::new(), Svf::new()];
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
        let start = Shaper::coefficients(self.amounts.map(|a| a.current()), parallel);
        self.amounts.iter_mut().for_each(|a| _ = a.skip(n as i32));
        let end = Shaper::coefficients(self.amounts.map(|a| a.current()), parallel);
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
            self.filter.iter_mut().for_each(Svf::reset);
            (self.tuned, self.q_fall) = (None, 1.0);
        }
        let key = (s.frequency.to_bits(), s.q.to_bits());
        if same && self.tuned != Some(key) {
            if let (Some((_, q)), Range::Around) = (self.tuned.replace(key), self.range) {
                self.q_fall *= f32::from_bits(q) / s.q;
            }
            let butterworth = std::f32::consts::FRAC_1_SQRT_2;
            let tune = match self.range {
                Range::Whole => None,
                Range::Below => Some((SvfMode::LowPass, butterworth)),
                Range::Above => Some((SvfMode::HighPass, butterworth)),
                Range::Around => Some((SvfMode::BandPass, s.q)),
            };
            if let Some((mode, q)) = tune {
                self.filter.iter_mut().for_each(|f| f.configure(mode, rate as f32, s.frequency, q, 0.0));
            }
        }
        let steps = 2.0 * n as f64;
        Some(Run {
            coefficients: start,
            coefficient_step: std::array::from_fn(|i| (end[i] - start[i]) / steps),
            gain,
            gain_step: std::array::from_fn(|i| (to[i] - gain[i]) / steps as f32),
            parallel,
        })
    }

    fn run(&mut self, run: Run, [xl, xr]: [&[f32]; 2], [yl, yr]: [&mut [f32]; 2], rail: &Rail, dc_pole: f64) {
        let pairs = || xl.iter().zip(xr);
        match self.mode {
            StereoMode::Left => self.signal(0, &run, xl.iter().copied(), rail, dc_pole, |i, d| yl[i] += d),
            StereoMode::Right => self.signal(0, &run, xr.iter().copied(), rail, dc_pole, |i, d| yr[i] += d),
            StereoMode::Stereo => {
                self.signal(0, &run, xl.iter().copied(), rail, dc_pole, |i, d| yl[i] += d);
                self.signal(1, &run, xr.iter().copied(), rail, dc_pole, |i, d| yr[i] += d);
            }
            StereoMode::Mid | StereoMode::Side | StereoMode::MidSide => {
                let mut next = 0;
                if self.mode != StereoMode::Side {
                    self.signal(0, &run, pairs().map(|(l, r)| 0.5 * (l + r)), rail, dc_pole, |i, d| {
                        yl[i] += d;
                        yr[i] += d;
                    });
                    next = 1;
                }
                if self.mode != StereoMode::Mid {
                    self.signal(next, &run, pairs().map(|(l, r)| 0.5 * (l - r)), rail, dc_pole, |i, d| {
                        yl[i] += d;
                        yr[i] -= d;
                    });
                }
            }
        }
    }

    /// Isolates and shapes the lane's signal `k`, and hands on what the shaping added.
    #[inline(always)]
    fn signal(&mut self, k: usize, run: &Run, input: impl Iterator<Item = f32>, rail: &Rail, dc_pole: f64, mut add: impl FnMut(usize, f32)) {
        let whole = self.range == Range::Whole;
        let moving = run.coefficient_step != [0.0; 5];
        // Locals, so the loop keeps them in registers.
        let (mut filter, mut shaper) = (self.filter[k].clone(), self.shaper[k]);
        let (mut c, mut gain) = (run.coefficients, run.gain[k]);
        // The band pass scales its output by 1 / Q, a jump for each step of Q: its input takes the step.
        let (fall, rise) = (self.q_fall, 1.0 / self.q_fall);
        for (i, x) in input.enumerate() {
            if moving {
                for (c, step) in c.iter_mut().zip(run.coefficient_step) {
                    *c += step;
                }
                shaper.follow(c);
            }
            gain += run.gain_step[k];
            let x = if whole { x } else { filter.process_sample(x * fall) * rise };
            add(i, gain * shaper.difference(x as f64, c, run.parallel, rail, dc_pole) as f32);
        }
        (self.filter[k], self.shaper[k]) = (filter, shaper);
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
    fn h3_the_shaper_matches_the_original() {
        let pole = (-TAU * DC_HZ / 96000.0).exp();
        let mut worst = 0.0f64;
        for (amounts, want) in ORIGINAL {
            let mut shaper = Shaper::default();
            // The original blocks the DC of its whole output, this one that of the added part.
            let (mut x1, mut blocked) = (0.0, 0.0);
            for i in 0..4000 {
                let t = i as f64 / 96000.0;
                let x = (0.8 * (TAU * 997.0 * t).sin() + 0.45 * (TAU * 6100.0 * t).sin()) as f32 as f64;
                blocked = x - x1 + pole * blocked;
                x1 = x;
                let y = blocked + shaper.difference(x, Shaper::coefficients(amounts, false), false, Rail::table(), pole);
                if i % 400 == 37 {
                    worst = worst.max((y - want[i / 400] as f64).abs());
                }
            }
        }
        println!("largest difference from the original: {worst:.2e}");
        // The original's DC blocker is 32-bit: its rounding alone is worth 4.7e-6 (-107 dB) here.
        assert!(worst < 5.0e-6, "{worst}");
    }

    /// The strongest component below 20 kHz that is no harmonic, dB under the tone, for a sine
    /// through `shape` at `factor` times 48 kHz, read at that rate, as ideal filters would leave it.
    fn alias(freq: usize, amplitude: f64, factor: usize, mut shape: impl FnMut(f64) -> f64) -> f64 {
        let n = 4800 * factor;
        let mut y: Vec<_> = (0..7 * n)
            .map(|i| shape(amplitude * (TAU * freq as f64 * i as f64 / (48000.0 * factor as f64)).sin()))
            .skip(6 * n) // the DC blocker settles first
            .map(|v| rustfft::num_complex::Complex::new(v, 0.0))
            .collect();
        rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut y);
        let alias = (2..2000).filter(|b| b * 10 % freq != 0).map(|b| y[b].norm()).fold(0.0, f64::max);
        20.0 * (alias / y[freq / 10].norm()).log10()
    }

    /// The measurement the factor of 2 was chosen from.
    #[test]
    fn h10_each_doubling_of_the_rate_lowers_the_aliasing() {
        let loud = ("all amounts 100 %, -1 dBFS", 1.0, 0.89);
        let quiet = ("all amounts 30 %, -12 dBFS", 0.3, 0.25);
        for (parallel, (title, amount, level)) in [(false, loud), (false, quiet), (true, loud), (true, quiet)] {
            let curve = if parallel { "band" } else { "main output" };
            println!("strongest alias below 20 kHz, dB under the tone, {curve}, {title}\n   tone      1x      2x      4x   Drive 1.0 (2x, no ADAA)");
            let mut worst = [f64::MIN; 3];
            for freq in (5010..20000).step_by(1000) {
                let row = [1usize, 2, 4].map(|factor| {
                    let mut shaper = Shaper::default();
                    let pole = (-TAU * DC_HZ / (48000.0 * factor as f64)).exp();
                    alias(freq, level, factor, |x| x + shaper.difference(x, Shaper::coefficients([amount; 4], parallel), parallel, Rail::table(), pole))
                });
                let drive = alias(freq, level, 2, |x| (9.0 * x).tanh() / 9.0);
                println!("{freq:>6} {:>7.1} {:>7.1} {:>7.1} {drive:>7.1}", row[0], row[1], row[2]);
                worst = std::array::from_fn(|k| worst[k].max(row[k]));
            }
            println!(" worst {:>7.1} {:>7.1} {:>7.1}", worst[0], worst[1], worst[2]);
            assert!(worst[1] < worst[0] - 15.0 && worst[2] < worst[1] - 10.0, "{worst:?}");
        }
    }
}
