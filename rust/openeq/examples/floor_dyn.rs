//! Floor of the dynamics work in the `golden --bench` setups: what any bit-exact build must still
//! compute for their dynamic bands, scheduled as fast as this core allows, timed min-of-N.
//!
//! Per band and sample the detector keeps five recurrences: the trigger biquad (5 mul, 4 add), the
//! envelope and the fast envelope (compare, select, sub, mul, add each) and the reference (sub, mul,
//! add), here all on the cheapest level, abs. None has a shortcut, and each reaches the audio or an
//! editor-visible value, now or once a setting changes. Four bands share a 128-bit vector and every
//! group runs in one loop, so the floor is the biquad's 13-cycle recurrence (add 3, mul 4, sub 3,
//! add 3) or the throughput of four pipes, whichever is slower. Per band and 64-sample control
//! interval it adds one log10f: the envelope in dB, which the editor shows. Redesigns, the Digital+
//! search, both detector channels of a stereo band and the band filters are left out, so this is a
//! lower bound.
//!
//!   cargo run --release --example floor_dyn [-- --bench-baseline FILE]
//!
//! With a `golden --bench-out` file it prints each setup's baseline load over its floor: the most
//! any bit-exact build could gain on that setup if everything but its dynamics cost nothing. It
//! also times the plugin's own detector (Energy bands, default settings, with each interval's gain
//! computation) one band at a time and four bands per call, and counts the samples of an interval
//! that, moved alone, change the envelope the editor shows: the samples no build may skip.

use openeq::dsp::dynamics::{DynamicsEngine, Inputs, Mix, Settings};
use std::hint::black_box;
use std::time::Instant;

const RATE: f64 = 48000.0;
const INTERVAL: f64 = 64.0;
const SAMPLES: usize = 4096;
const ROUNDS: usize = 2000;

/// (setup, dynamic bands, internal rate over the host's: kitchen runs at 2x)
const SETUPS: [(&str, usize, f64); 7] = [("dyn4", 4, 1.0), ("dyn12", 12, 1.0), ("dyn32", 32, 1.0), ("dyn-lookahead", 6, 1.0), ("split+dyn", 3, 1.0), ("kitchen", 8, 2.0), ("kitchen-ultra", 8, 2.0)];

/// Four bands' detector state, one band per lane.
#[derive(Clone, Copy, Default)]
struct Group {
    s1: [f32; 4],
    s2: [f32; 4],
    env: [f32; 4],
    fast: [f32; 4],
    reference: [f32; 4],
}

struct Coefficients {
    b: [f32; 3],
    a: [f32; 2],
    attack: f32,
    release: f32,
    fast: f32,
    reference: f32,
}

impl Coefficients {
    /// A 1 kHz band-pass (Q 0.7), 15 ms attack, 150 ms release, the 1 ms and 80 ms followers.
    fn new(sr: f32) -> Self {
        let n = 1.0 / (std::f32::consts::PI * 1000.0 / sr).tan();
        let iq = 1.0 / 0.7;
        let c1 = 1.0 / (1.0 + iq * n + n * n);
        let follower = |ms: f32| (-1.0 / (sr * ms / 1000.0)).exp();
        Self {
            b: [c1 * n * iq, 0.0, -c1 * n * iq],
            a: [c1 * 2.0 * (1.0 - n * n), c1 * (1.0 - iq * n + n * n)],
            attack: follower(15.0),
            release: follower(150.0),
            fast: follower(1.0),
            reference: follower(80.0),
        }
    }
}

/// One sample for four bands: the plugin's per-band arithmetic, lane by lane.
#[inline(always)]
#[allow(clippy::needless_range_loop)] // the lane indexes six arrays
fn step(g: &mut Group, x: &[f32; 4], k: &Coefficients) {
    for l in 0..4 {
        let y = x[l] * k.b[0] + g.s1[l];
        g.s1[l] = x[l] * k.b[1] - y * k.a[0] + g.s2[l];
        g.s2[l] = x[l] * k.b[2] - y * k.a[1];
        let level = y.abs();
        let follow = if level > g.env[l] { k.attack } else { k.release };
        g.env[l] = level + follow * (g.env[l] - level);
        let ff = if level > g.fast[l] { k.fast } else { k.release };
        g.fast[l] = level + ff * (g.fast[l] - level);
        let r = x[l].abs();
        g.reference[l] = r + k.reference * (g.reference[l] - r);
    }
}

fn noise(i: usize, lane: usize) -> f32 {
    let mut x = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((lane as u64 + 1) << 48);
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 29;
    (x >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}

/// The fastest of `ROUNDS` runs of `f`, in ns per `per`.
fn min_ns(per: usize, mut f: impl FnMut()) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..ROUNDS {
        let t = Instant::now();
        f();
        best = best.min(t.elapsed().as_nanos() as f64);
    }
    best / per as f64
}

/// ns per sample for `G` groups of four bands, every group in the same loop.
fn detector<const G: usize>(k: &Coefficients) -> f64 {
    let x: Vec<[[f32; 4]; G]> = (0..SAMPLES).map(|i| std::array::from_fn(|g| std::array::from_fn(|l| 0.3 * noise(i, 4 * g + l)))).collect();
    let mut groups = [Group::default(); G];
    min_ns(SAMPLES, || {
        for xs in black_box(&x) {
            for (g, xg) in groups.iter_mut().zip(xs) {
                step(g, xg, k);
            }
        }
        black_box(&groups);
    })
}

fn detector_ns(groups: usize, k: &Coefficients) -> f64 {
    match groups {
        1 => detector::<1>(k),
        2 => detector::<2>(k),
        3 => detector::<3>(k),
        8 => detector::<8>(k),
        n => panic!("no kernel for {n} groups"),
    }
}

/// ns per sample of the plugin's detector for `bands` Energy bands with default settings over
/// 64-sample control intervals: one band at a time (`advance`) or four per call (`advance_lanes`).
fn plugin_detector(bands: usize, lanes: bool) -> f64 {
    let mut engines: Vec<DynamicsEngine> = (0..bands).map(|_| DynamicsEngine::default()).collect();
    for e in &mut engines {
        e.prepare(RATE, 512);
        e.set_trigger_filter(1000.0, 0.7);
    }
    let x: Vec<Vec<f32>> = (0..2).map(|c| (0..SAMPLES).map(|i| 0.3 * noise(i, 64 + c)).collect()).collect();
    let s = Settings::default();
    let mut out = [0.0f32; 4];
    min_ns(SAMPLES, || {
        for (l, r) in x[0].chunks(64).zip(x[1].chunks(64)) {
            let inputs = Inputs { left: l, right: r, mix: Mix::Energy, rel_left: None, rel_right: None, rel_mix: Mix::Energy };
            if lanes {
                let mut group = [(0, inputs, s); 4];
                for first in (0..bands).step_by(4) {
                    let m = (bands - first).min(4);
                    for (k, g) in group[..m].iter_mut().enumerate() {
                        g.0 = first + k;
                    }
                    DynamicsEngine::advance_lanes(&mut engines, &group[..m], &mut out);
                }
            } else {
                for e in &mut engines {
                    out[0] = e.advance(Some(l), Some(r), l.len(), Mix::Energy, None, None, Mix::Energy, &s);
                }
            }
        }
        black_box(&out);
    })
}

/// Of a 64-sample interval's detector samples, how many change the bits of the envelope the editor
/// shows at the interval's end when each alone moves by 1e-3.
fn perturbation() -> usize {
    let x: Vec<f32> = (0..64).map(|i| 0.3 * noise(i, 7)).collect();
    let envelope_bits = |x: &[f32]| {
        let mut e = DynamicsEngine::default();
        e.prepare(RATE, x.len());
        e.set_trigger_filter(1000.0, 0.7);
        e.advance(Some(x), Some(x), x.len(), Mix::Left, None, None, Mix::Left, &Settings::default());
        e.envelope_db().to_bits()
    };
    let base = envelope_bits(&x);
    let moved = |k: usize| {
        let mut y = x.clone();
        y[k] += 1.0e-3;
        envelope_bits(&y) != base
    };
    (0..x.len()).filter(|&k| moved(k)).count()
}

/// ns per call of `f` over envelope-like levels, calls independent of each other.
fn libm_ns(f: impl Fn(f32) -> f32) -> f64 {
    let xs: Vec<f32> = (0..1024).map(|i| 1.0e-4 + i as f32 * 7.3e-4).collect();
    min_ns(xs.len(), || {
        let mut s = 0.0;
        for &x in black_box(&xs) {
            s += f(x);
        }
        black_box(s);
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let baseline: Vec<(String, usize, f64)> = args
        .iter()
        .position(|a| a == "--bench-baseline")
        .and_then(|i| args.get(i + 1))
        .map(|path| std::fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {path}: {e}")))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            Some((w.first()?.to_string(), w.get(1)?.parse().ok()?, w.get(2)?.parse().ok()?))
        })
        .collect();
    println!("perturbation: {} of 64 samples, each moved alone by 1e-3, change the envelope the editor shows", perturbation());
    let log10_ns = libm_ns(f32::log10);
    println!("log10f: {log10_ns:.2} ns per call");
    for groups in [1, 2, 3, 8] {
        let k = Coefficients::new(RATE as f32);
        let ns = detector_ns(groups, &k);
        println!("floor detector, {groups} group(s) of 4 bands in one loop: {ns:.3} ns per sample, {:.3} ns per band and sample", ns / (4 * groups) as f64);
    }
    for bands in [4, 32] {
        let per_band = |lanes| plugin_detector(bands, lanes) / bands as f64;
        println!("plugin detector, {bands} Energy bands, per band and sample: advance {:.3} ns, advance_lanes {:.3} ns", per_band(false), per_band(true));
    }
    println!();
    println!("{:<14} {:>5} {:>10} {:>10} {:>9} {:>12} {:>12}", "setup", "bands", "floor %", "detector %", "log10f %", "base/floor 64", "base/floor 512");
    for (name, bands, over) in SETUPS {
        let rate = RATE * over;
        let k = Coefficients::new(rate as f32);
        let detector = detector_ns(bands.div_ceil(4), &k) * rate;
        let meter = bands as f64 * rate / INTERVAL * log10_ns;
        let floor = (detector + meter) * 1.0e-9;
        let ratio = |block| baseline.iter().find(|(n, b, _)| n == name && *b == block).map(|(_, _, base)| format!("{:.1}x", base / floor)).unwrap_or_else(|| "-".into());
        println!("{name:<14} {bands:>5} {:>10.4} {:>10.4} {:>9.4} {:>12} {:>12}", floor * 100.0, detector * 1.0e-7, meter * 1.0e-7, ratio(64), ratio(512));
    }
}
