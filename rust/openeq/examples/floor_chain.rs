//! The band chain's floor: the filter arithmetic each bench configuration cannot avoid, timed at
//! this machine's peak, next to what the unoptimized build spent on a whole block.
//!
//! `cargo run --release --example floor_chain [reps]`
//!
//! A bit-exact chain must run every stage's direct form II transposed arithmetic on every lane
//! and sample: no fusing, no reordering, no stage left out (the perturbation check below shows
//! each changes output bits). Counted per stage, as a lower bound: one multiply per coefficient
//! other than 0 and +-1 and one addition per sum of two terms that can both be non-zero (9 for a
//! second-order stage, 5 first-order, 0 for an identity stage); in double-double precision a
//! multiply becomes a scale of at least 5 operations and an addition an add of 11. Conversions,
//! mid/side matrixing and wet mixing are left out, so the floor is low. A chain of identity
//! stages (default) does no arithmetic, but must still look at every input sample: it changes
//! -0, subnormals, infinities and NaN, so its floor is classifying the block's samples.
//!
//! The counts were taken from the bench configurations' designed stages (golden's bench, 48 kHz
//! stereo): lane-ops per chain sample, the chain's rate over the host rate, and chains per block
//! (the split runs the chain twice).
use std::hint::black_box;
use std::time::Instant;

const CONFIGS: [(&str, f64, f64, f64); 9] = [
    ("default", 0.0, 1.0, 1.0),
    ("typesA", 1107.0, 1.0, 1.0),
    ("typesB", 1209.0, 1.0, 1.0),
    ("cuts", 1307.0, 1.0, 1.0),
    ("pans", 562.0, 1.0, 1.0),
    ("ultra", 4500.0, 1.0, 1.0),
    ("kitchen-ultra", 10278.0, 2.0, 2.0),
    ("os2x", 101.0, 2.0, 1.0),
    ("dplus", 142.0, 1.0, 1.0),
];
/// The unoptimized build (bench medians, percent of real time) at 64 and 512: the whole block, then
/// the chain alone (that build less one whose band chain returns at once, run interleaved with it).
const BASELINE: [(f64, f64, f64, f64); 9] = [
    (0.5187750, 0.2144531, 0.1031, 0.1340),
    (2.5312500, 2.6933625, 1.9938, 2.6074),
    (2.6906250, 2.9628844, 2.2031, 2.8707),
    (2.6906250, 3.1246125, 2.2749, 3.0383),
    (1.4718750, 1.4793000, 1.0594, 1.3922),
    (5.7969000, 5.4929719, 5.2720, 5.2680),
    (637.03125, 621.56602, 44.3515, 62.9496),
    (2.4218250, 2.1214875, 0.6564, 0.6250),
    (34.031250, 4.7121094, 0.3595, 0.4703),
];

/// The chain's stage: 5 multiplies and 4 additions per lane.
#[inline(always)]
fn step(x: [f64; 2], c: &[f64; 5], z: &mut [[f64; 2]; 2]) -> [f64; 2] {
    let [b0, b1, b2, a1, a2] = *c;
    let [z1, z2] = *z;
    let out = [x[0] * b0 + z1[0], x[1] * b0 + z1[1]];
    *z = [[x[0] * b1 - out[0] * a1 + z2[0], x[1] * b1 - out[1] * a1 + z2[1]], [x[0] * b2 - out[0] * a2, x[1] * b2 - out[1] * a2]];
    out
}

const C: [f64; 5] = [0.2, 0.31, 0.17, -0.9, 0.35];

/// G independent two-lane stages interleaved sample by sample: the best time per sample, in ns.
#[inline(never)]
fn run<const G: usize>(x: &mut [[[f64; 2]; G]], reps: usize) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..reps {
        for (t, v) in x.iter_mut().enumerate() {
            *v = [[(t % 13) as f64 * 0.01 - 0.06, 0.02]; G];
        }
        let mut z = [[[0.0; 2]; 2]; G];
        let t0 = Instant::now();
        for v in x.iter_mut() {
            for (x, z) in v.iter_mut().zip(&mut z) {
                *x = step(*x, black_box(&C), z);
            }
        }
        best = best.min(t0.elapsed().as_secs_f64());
        black_box(&x);
    }
    best * 1e9 / x.len() as f64
}

/// +0 or a normal number: what an identity stage returns unchanged.
fn plain(x: f32) -> bool {
    let b = x.to_bits();
    b == 0 || ((b >> 23) & 0xff).wrapping_sub(1) < 0xfe
}

/// Classifying `len` samples: the best time, in ns (100 at a time: the clock ticks every ~42 ns).
fn classify(len: usize, reps: usize) -> f64 {
    let x: Vec<f32> = (0..len).map(|i| (i as f32 * 0.37).sin()).collect();
    let mut best = f64::MAX;
    for _ in 0..reps {
        let t0 = Instant::now();
        for _ in 0..100 {
            black_box(black_box(&x).iter().fold(true, |ok, &v| ok & plain(v)));
        }
        best = best.min(t0.elapsed().as_secs_f64());
    }
    best * 1e9 / 100.0
}

/// A cascade over `x`, with one change to the arithmetic: 0 none, 1 a fused multiply-add,
/// 2 a reordered sum, 3 the last stage left out. Returns the output bits.
fn cascade(x: &[f32], stages: &[[f64; 5]], change: u32) -> Vec<u32> {
    let mut z = vec![[0.0f64; 2]; stages.len()];
    let keep = if change == 3 { stages.len() - 1 } else { stages.len() };
    x.iter()
        .map(|&v| {
            let mut v = v as f64;
            for (c, z) in stages[..keep].iter().zip(&mut z) {
                let out = if change == 1 { v.mul_add(c[0], z[0]) } else { v * c[0] + z[0] };
                z[0] = if change == 2 { v * c[1] - (out * c[3] - z[1]) } else { v * c[1] - out * c[3] + z[1] };
                z[1] = v * c[2] - out * c[4];
                v = out;
            }
            (v as f32).to_bits()
        })
        .collect()
}

fn main() {
    let reps = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(2000);
    let n = 512;
    let one = run::<1>(&mut vec![[[0.0; 2]; 1]; n], reps);
    let peak = [
        run::<6>(&mut vec![[[0.0; 2]; 6]; n], reps) / 6.0,
        run::<8>(&mut vec![[[0.0; 2]; 8]; n], reps) / 8.0,
        run::<10>(&mut vec![[[0.0; 2]; 10]; n], reps) / 10.0,
        run::<12>(&mut vec![[[0.0; 2]; 12]; n], reps) / 12.0,
    ]
    .into_iter()
    .fold(f64::MAX, f64::min);
    let lane_ops_per_ns = 18.0 / peak;
    println!("one stage alone (its recurrence): {one:.3} ns per sample");
    println!("interleaved stages at peak: {peak:.3} ns per two-lane stage-sample = {lane_ops_per_ns:.2} lane-ops per ns");

    // A low shelf, a bell and a high cut: their exact sum of products, and three cheaper variants.
    let stages = [
        [1.000_812_8, -1.996_401_2, 0.995_605_6, -1.996_406_1, 0.996_414_9],
        [1.002_301_5, -1.871_093_4, 0.900_337_9, -1.871_093_4, 0.902_639_5],
        [0.000_975_3, 0.001_950_6, 0.000_975_3, -1.910_928_6, 0.914_829_8],
    ];
    let x: Vec<f32> = (0..48000).map(|i| ((i as f32) * 0.0137).sin() * 0.5 + ((i as f32) * 0.291).sin() * 0.25).collect();
    let exact = cascade(&x, &stages, 0);
    for (change, what) in [(1, "a fused multiply-add"), (2, "a reordered sum"), (3, "the high cut left out")] {
        let differ = cascade(&x, &stages, change).iter().zip(&exact).filter(|(a, b)| a != b).count();
        println!("perturbation, {what}: {differ} of {} output samples change bits", x.len());
    }

    println!("\nconfig          block  lane-ops/sample  floor us  floor %  whole %  whole/floor  chain %  chain/floor");
    for ((name, ops, rate, chains), (w64, w512, c64, c512)) in CONFIGS.into_iter().zip(BASELINE) {
        for (block, base, chain) in [(64.0, w64, c64), (512.0, w512, c512)] {
            let samples = block * rate;
            let busy = ops * samples * chains / lane_ops_per_ns;
            let floor = if ops > 0.0 { busy.max(samples * one) } else { classify(2 * samples as usize, reps) };
            let pct = floor / (block / 48000.0 * 1e9) * 100.0;
            println!("{name:<14}  {block:5}  {:15}  {:8.3}  {pct:7.4}  {base:7.4}  {:11.1}  {chain:7.4}  {:11.1}", ops * rate * chains, floor / 1000.0, base / pct, chain / pct);
        }
    }
}
