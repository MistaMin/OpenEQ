//! Floors of the FFT and resampler work (linear phase, resonance suppressor, split, 2x
//! oversampling, drive): the transforms, library calls and multiply-adds a bit-exact
//! implementation must still make, timed alone (min of N) for one bench block (48 kHz, stereo,
//! sidechain), next to that block's median cost in the unoptimized build. Then perturbations: the
//! same values computed another way (another FFT plan, two real transforms packed in one complex
//! one, one inverse transform for two paths, another summation order, a fused multiply-add, a
//! cheaper logarithm) change output bits, so none of that work can be merged or reordered away.
//!
//!     cargo run --release --example floor_fft -- [--bench-baseline FILE] [--reps N]
//!
//! FILE: `golden --bench --bench-out FILE` of the unoptimized build (setup, block, median load).

use openeq::dsp::fft::{Cf, Fft};
use openeq::dsp::halfband::Halfband;
use openeq::dsp::resonance::{ResonanceEngine, Settings as SpectralSettings};
use openeq::dsp::split::{Settings as SplitSettings, SplitSeparator};
use openplugin::dsp::MinPhaseHalfband;
use rustfft::FftPlannerScalar;
use std::collections::BTreeMap;
use std::hint::black_box;
use std::time::Instant;

const RATE: f64 = 48000.0;
/// The engine's control interval: with a dynamic band on, linear phase runs once per 64 samples.
const PIECE: usize = 64;

/// Minimum over `reps` runs of `f`, in microseconds.
fn min_us(reps: usize, mut f: impl FnMut()) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..reps {
        let t = Instant::now();
        f();
        best = best.min(t.elapsed().as_secs_f64());
    }
    best * 1e6
}

fn noise(n: usize, seed: u32) -> Vec<f32> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (s >> 8) as f32 / (1u32 << 23) as f32 - 1.0
        })
        .collect()
}

fn complex(v: &[f32]) -> Vec<Cf> {
    v.iter().map(|&x| Cf::new(x, 0.0)).collect()
}

fn differing(a: &[f32], b: &[f32]) -> usize {
    a.iter().zip(b).filter(|(x, y)| x.to_bits() != y.to_bits()).count()
}

fn flat(v: &[Cf]) -> Vec<f32> {
    v.iter().flat_map(|c| [c.re, c.im]).collect()
}

/// A 64-sample chunk zero-padded to `n` points, as the linear-phase engine transforms it.
fn padded_chunk(n: usize, seed: u32) -> Vec<Cf> {
    let mut v = complex(&noise(PIECE, seed));
    v.resize(n, Cf::default());
    v
}

/// Separate multiplies and adds per microsecond: 112 independent `a + c * a` chains, which stay in
/// 28 vector registers, so only the arithmetic pipes limit the rate.
fn peak_ops_per_us(reps: usize) -> f64 {
    const W: usize = 112;
    let iters = 2048;
    let mut acc = [1.0f32; W];
    let us = min_us(reps, || {
        let mut a = black_box(acc);
        let c = black_box(1.0e-7f32);
        for _ in 0..iters {
            for v in a.iter_mut() {
                *v += c * *v;
            }
        }
        acc = black_box(a);
    });
    (2 * iters * W) as f64 / us
}

/// Microseconds per call of `f` over `xs`.
fn per_call_us(reps: usize, xs: &[f32], f: impl Fn(f32) -> f32) -> f64 {
    let mut out = vec![0.0f32; xs.len()];
    min_us(reps, || {
        for (o, &x) in out.iter_mut().zip(black_box(xs)) {
            *o = f(x);
        }
        black_box(&mut out);
    }) / xs.len() as f64
}

/// Cheapest run of the frame-less 64-sample blocks between two frames of `process`, per block.
fn ring_block_us(reps: usize, blocks_per_hop: usize, mut process: impl FnMut()) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..reps {
        let t = Instant::now();
        for _ in 0..blocks_per_hop - 1 {
            process();
        }
        best = best.min(t.elapsed().as_secs_f64());
        process();
    }
    best * 1e6 / (blocks_per_hop - 1) as f64
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let reps: usize = arg("--reps").and_then(|x| x.parse().ok()).unwrap_or(300);
    let base: BTreeMap<(String, usize), f64> = arg("--bench-baseline")
        .map(|path| {
            std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
                .lines()
                .filter_map(|l| {
                    let w: Vec<&str> = l.split_whitespace().collect();
                    let block: usize = w.get(1)?.parse().ok()?;
                    let load: f64 = w.get(2)?.parse().ok()?;
                    Some(((w[0].to_string(), block), load * block as f64 / RATE * 1e6))
                })
                .collect()
        })
        .unwrap_or_default();

    println!("Transforms as the engines call them (out of place, min of {reps}):");
    let (mut fwd, mut inv) = ([0.0f64; 16], [0.0f64; 16]);
    for order in 10..=15u32 {
        let n = 1usize << order;
        let mut fft = Fft::new(order);
        let input = padded_chunk(n, order);
        let mut out = vec![Cf::default(); n];
        let o = order as usize;
        fwd[o] = min_us(reps, || fft.forward_into(black_box(&input), &mut out));
        inv[o] = min_us(reps, || fft.inverse_unscaled_into(black_box(&input), &mut out));
        println!("  {n:6} points: forward {:8.2} us  inverse {:8.2} us", fwd[o], inv[o]);
    }

    let peak = peak_ops_per_us(reps);
    let sdk = MinPhaseHalfband::design(RATE, 0.45 * RATE, 80.0).expect("half-band design");
    // Per host sample: the upsampler's two phase sums; the downsampler's two phase sums and their
    // add. A sum over k nonzero taps needs k multiplies and k - 1 adds (counting zero taps and the
    // exact gain of 2 as free keeps this a lower bound).
    let nonzero = |phase: usize| sdk.taps().iter().skip(phase).step_by(2).filter(|t| **t != 0.0).count() as f64;
    let (k_even, k_odd) = (nonzero(0), nonzero(1));
    let sums = (2.0 * k_even - 1.0) + (2.0 * k_odd - 1.0);
    let (up_ops, down_ops) = (sums, sums + 1.0);
    let spectrum: Vec<f32> = noise(4096, 3).iter().map(|v| v * 100.0).collect();
    let powers: Vec<f32> = noise(2048, 4).iter().map(|v| (v.abs() + 1.0e-6).powi(3)).collect();
    let cuts: Vec<f32> = noise(2048, 5).iter().map(|v| -0.115_129_255 * 20.0 * (v + 1.0)).collect();
    let drives: Vec<f32> = noise(2048, 6).iter().map(|v| 4.0 * v).collect();
    let hypot = per_call_us(reps, &spectrum[..2048], |x| x.hypot(black_box(37.0)));
    let log10 = per_call_us(reps, &powers, |p| 10.0 * (p + 1.0e-20).log10());
    let exp = per_call_us(reps, &cuts, f32::exp);
    let tanh = per_call_us(reps, &drives, f32::tanh);
    println!("Peak separate multiply/add rate: {peak:.0} per us; half-band nonzero taps: {k_even} even, {k_odd} odd");
    println!("Library calls, ns per call: hypotf {:.2}  log10f {:.2}  expf {:.2}  tanhf {:.2}", hypot * 1e3, log10 * 1e3, exp * 1e3, tanh * 1e3);

    let mut hb = Halfband::design(RATE, 0.45 * RATE, 80.0).expect("half-band design");
    let mut sdk_run = sdk.clone();
    let x512 = noise(512, 8);
    let mut y1024 = vec![0.0f32; 1024];
    let mut y512 = vec![0.0f32; 512];
    let ours = min_us(reps, || {
        hb.upsample_2x(black_box(&x512), &mut y1024);
        hb.downsample_2x(&y1024, &mut y512);
    });
    let theirs = min_us(reps, || {
        sdk_run.upsample_2x(black_box(&x512), &mut y1024);
        sdk_run.downsample_2x(&y1024, &mut y512);
    });
    println!(
        "Half-band up + down, one channel, 512 samples: SDK {theirs:.2} us, in-crate {ours:.2} us, floor {:.2} us",
        512.0 * (up_ops + down_ops) / peak
    );

    let mut res = ResonanceEngine::default();
    res.prepare(RATE);
    let rs = SpectralSettings { depth: 0.7, ..Default::default() };
    let (mut rl, mut rr) = (noise(PIECE, 9), noise(PIECE, 10));
    let res_ring = ring_block_us(reps, 8, || res.process(&mut rl, Some(&mut rr), PIECE, &rs, None, None));
    let mut split = SplitSeparator::default();
    split.prepare(RATE);
    let ss = SplitSettings::default();
    let (sl, sr) = (noise(PIECE, 11), noise(PIECE, 12));
    let mut outs = vec![vec![0.0f32; PIECE]; 4];
    let split_ring = ring_block_us(reps, 4, || {
        let [tl, tr, xl, xr] = &mut outs[..] else { return };
        split.process(&sl, Some(&sr), tl, tr, xl, xr, PIECE, &ss);
    });

    // Per bench block: the setups' work in this area (48 kHz, stereo kernel with cross paths, so
    // four inverse transforms per piece; sidechain present, so it is upsampled under 2x).
    let lp = |order: usize, pieces: f64| pieces * (2.0 * fwd[order] + 4.0 * inv[order]);
    let halfband = |ups: f64, downs: f64, n: f64| n * (ups * up_ops + downs * down_ops) / peak;
    let spectral_frame = 2.0 * (fwd[11] + inv[11]) + 2.0 * 1025.0 * (hypot + log10 + exp);
    let split_frame = 2.0 * (fwd[10] + inv[10]);
    println!();
    println!("{:<10} {:>5} {:>10} {:>10} {:>10}   what the floor counts", "setup", "block", "floor us", "base us", "base/floor");
    for block in [64usize, 512] {
        let b = block as f64;
        let pieces = b / PIECE as f64;
        let rows: [(&str, f64, String); 13] = [
            ("lp-q0", lp(12, pieces), format!("{pieces} x (2 forward + 4 inverse 4096-point)")),
            ("lp-q1", lp(13, pieces), format!("{pieces} x (2 forward + 4 inverse 8192-point)")),
            ("lp-q2", lp(14, pieces), format!("{pieces} x (2 forward + 4 inverse 16384-point)")),
            ("lp-q3", lp(15, pieces), format!("{pieces} x (2 forward + 4 inverse 32768-point)")),
            ("analog", lp(13, pieces), "as lp-q1 (quality 1)".into()),
            ("mix", lp(13, pieces), "as lp-q1 (quality 1)".into()),
            ("analog-zl", lp(13, pieces), "as lp-q1 (quality 1)".into()),
            ("offline", lp(15, 2.0 * pieces) + halfband(4.0, 2.0, b), format!("{} x 32768-point pieces at 2x, half-band", 2.0 * pieces)),
            ("spectral", (b / 512.0).floor() * spectral_frame, spectral_note(block, res_ring)),
            ("split", (b / 256.0).floor() * split_frame, split_note(block, split_ring)),
            ("split+dyn", (b / 256.0).floor() * split_frame, split_note(block, split_ring)),
            ("os2x", halfband(4.0, 2.0, b), format!("half-band: 2 up, 2 sidechain up, 2 down x {block}")),
            ("drive", halfband(2.0, 2.0, b) + 4.0 * b * tanh, format!("half-band 2 up + 2 down, {} tanhf", 4 * block)),
        ];
        for (name, floor, what) in rows {
            let base_us = base.get(&(name.to_string(), block)).copied();
            let shown = |v: Option<f64>| v.map(|v| format!("{v:10.2}")).unwrap_or_else(|| format!("{:>10}", "-"));
            let ratio = base_us.filter(|_| floor > 0.0).map(|b| b / floor);
            let floor_shown = if floor > 0.0 { Some(floor) } else { None };
            let ratio_shown = ratio.map(|r| format!("{r:9.1}x")).unwrap_or_else(|| format!("{:>10}", "-"));
            println!("{name:<10} {block:>5} {} {} {ratio_shown}   {what}", shown(floor_shown), shown(base_us));
        }
    }

    println!();
    println!("Perturbations (each count > 0: that shortcut changes output bits):");
    let n = 4096;
    let mut fft = Fft::new(12);
    let scale = fft.inverse_scale();
    let (x0, x1) = (padded_chunk(n, 21), padded_chunk(n, 22));
    let mut ours = vec![Cf::default(); n];
    fft.forward_into(&x0, &mut ours);
    let mut scalar = x0.clone();
    FftPlannerScalar::<f32>::new().plan_fft_forward(n).process(&mut scalar);
    println!("  4096-point forward, scalar plan for the vector one: {} of {} values differ", differing(&flat(&ours), &flat(&scalar)), 2 * n);
    let mut spec1 = vec![Cf::default(); n];
    fft.forward_into(&x1, &mut spec1);
    let packed: Vec<Cf> = x0.iter().zip(&x1).map(|(a, b)| Cf::new(a.re, b.re)).collect();
    let mut z = vec![Cf::default(); n];
    fft.forward_into(&packed, &mut z);
    let unpacked: Vec<Cf> = (0..n).map(|i| (z[i] + z[(n - i) % n].conj()) * 0.5).collect();
    println!("  two real forwards as one complex transform: {} of {} values differ", differing(&flat(&ours), &flat(&unpacked)), 2 * n);
    let mut kernel = |seed| {
        let mut h = complex(&noise(2048, seed));
        h.resize(n, Cf::default());
        let mut s = vec![Cf::default(); n];
        fft.forward_into(&h, &mut s);
        s
    };
    let (h0, h1) = (kernel(23), kernel(24));
    let p0: Vec<Cf> = ours.iter().zip(&h0).map(|(&x, &h)| x * h).collect();
    let p1: Vec<Cf> = spec1.iter().zip(&h1).map(|(&x, &h)| x * h).collect();
    let (mut t0, mut t1, mut t) = (vec![Cf::default(); n], vec![Cf::default(); n], vec![Cf::default(); n]);
    fft.inverse_unscaled_into(&p0, &mut t0);
    fft.inverse_unscaled_into(&p1, &mut t1);
    let used = PIECE + 2048 - 1;
    let two: Vec<f32> = (0..used).map(|i| (t0[i].re * scale + 0.0) + (t1[i].re * scale + 0.0)).collect();
    let sum: Vec<Cf> = p0.iter().zip(&p1).map(|(a, b)| a + b).collect();
    fft.inverse_unscaled_into(&sum, &mut t);
    let one: Vec<f32> = (0..used).map(|i| t[i].re * scale + 0.0).collect();
    println!("  one inverse for the two paths into a channel: {} of {used} outputs differ", differing(&two, &one));
    let both: Vec<Cf> = p0.iter().zip(&p1).map(|(a, b)| a + Cf::new(-b.im, b.re)).collect();
    fft.inverse_unscaled_into(&both, &mut t);
    let first: Vec<f32> = (0..used).map(|i| t0[i].re).collect();
    let packed_first: Vec<f32> = (0..used).map(|i| t[i].re).collect();
    println!("  two real inverses as one complex transform: {} of {used} outputs differ", differing(&first, &packed_first));

    let taps = sdk.taps();
    let even: Vec<f32> = taps.iter().step_by(2).copied().collect();
    let x = noise(1024, 25);
    let mut reference = vec![0.0f32; 2048];
    sdk.clone().upsample_2x(&x, &mut reference);
    let at = |i: usize, t: usize| if t <= i { x[i - t] } else { 0.0 };
    let in_order: Vec<f32> = (0..1024).map(|i| 2.0 * even.iter().enumerate().fold(-0.0f32, |s, (t, &c)| s + c * at(i, t))).collect();
    let reversed: Vec<f32> = (0..1024).map(|i| 2.0 * even.iter().enumerate().rev().fold(-0.0f32, |s, (t, &c)| s + c * at(i, t))).collect();
    let fused: Vec<f32> = (0..1024).map(|i| 2.0 * even.iter().enumerate().fold(-0.0f32, |s, (t, &c)| c.mul_add(at(i, t), s))).collect();
    let sdk_even: Vec<f32> = reference.iter().step_by(2).copied().collect();
    println!(
        "  half-band upsampler (even outputs): tap order {} (the model), reverse order {}, fused multiply-add {} of 1024 differ",
        differing(&sdk_even, &in_order),
        differing(&sdk_even, &reversed),
        differing(&sdk_even, &fused)
    );
    let db: Vec<f32> = powers.iter().map(|&p| 10.0 * (p + 1.0e-20).log10()).collect();
    let via_ln: Vec<f32> = powers.iter().map(|&p| 10.0 * ((p + 1.0e-20).ln() * std::f32::consts::LOG10_E)).collect();
    println!("  level in dB with ln * log10(e) for log10f: {} of {} differ", differing(&db, &via_ln), db.len());
}

fn spectral_note(block: usize, ring: f64) -> String {
    if block < 512 {
        format!("no frame in the median block (1 per 8); its ring I/O here costs {ring:.3} us")
    } else {
        format!("{} frame: 2 forward + 2 inverse 2048-point, 2050 x (hypotf, log10f, expf)", block / 512)
    }
}

fn split_note(block: usize, ring: f64) -> String {
    if block < 256 {
        format!("no frame in the median block (1 per 4); its ring I/O here costs {ring:.3} us")
    } else {
        format!("{} frames: 2 forward + 2 inverse 1024-point each", block / 256)
    }
}
