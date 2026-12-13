//! Floor of the per-block work on this machine, for a 64-frame stereo block with a stereo sidechain:
//! every band off ("idle") and the factory default (three bells). The kernels below do only what
//! has to stay when every sample, meter and analyzer value is bit-exact, as cheaply as
//! bit-exactness allows; next to them, the machine's limits and the lower bounds they give. Every
//! time is the minimum over many runs.
//!
//!   cargo run --release --example floor_block [-- --bench-baseline FILE]
//!
//! With a file from `golden --bench --bench-out FILE` it also prints the largest speed-up each
//! bound leaves for `default 64` and `idle 64`.

#[cfg(not(target_arch = "aarch64"))]
fn main() {
    eprintln!("floor_block measures 64-bit ARM only");
}

#[cfg(target_arch = "aarch64")]
fn main() {
    // SAFETY: NEON is part of every 64-bit ARM target.
    unsafe { floor::run() }
}

#[cfg(target_arch = "aarch64")]
mod floor {
    use core::arch::aarch64::*;
    use std::hint::black_box;
    use std::time::Instant;

    const N: usize = 64;
    const RING: usize = 4096;
    /// One 64-frame block at 48 kHz, in ns: the bench's load is time / PERIOD_NS.
    const PERIOD_NS: f64 = N as f64 / 48_000.0 * 1.0e9;

    /// The least time per call of `f`, over `runs` runs of `reps` calls, in ns.
    fn min_ns(runs: usize, reps: usize, mut f: impl FnMut()) -> f64 {
        let mut best = f64::MAX;
        for _ in 0..runs {
            let t = Instant::now();
            for _ in 0..reps {
                f();
            }
            best = best.min(t.elapsed().as_secs_f64() * 1.0e9 / reps as f64);
        }
        best
    }

    const STEPS: usize = 20_000;

    /// f64 operations per ns: 16 independent two-lane chains, half multiplies, half adds.
    #[target_feature(enable = "neon")]
    fn f64_ops_per_ns() -> f64 {
        let (m, a) = (vdupq_n_f64(black_box(0.999_999_999)), vdupq_n_f64(black_box(1.0e-12)));
        let mut acc = [vdupq_n_f64(1.0); 16];
        let ns = min_ns(300, 1, || {
            for _ in 0..STEPS {
                for k in 0..8 {
                    acc[2 * k] = vmulq_f64(acc[2 * k], m);
                    acc[2 * k + 1] = vaddq_f64(acc[2 * k + 1], a);
                }
            }
            black_box(&mut acc);
        });
        (STEPS * 16 * 2) as f64 / ns
    }

    /// ns per operation when each waits for the one before.
    fn latencies() -> (f64, f64, f64) {
        let (r32, r64, t) = black_box((0.999_99f32, 0.999_999_99f64, 1.0e-9f64));
        let (mut x32, mut x64, mut s) = (1.0f32, 1.0f64, 1.0f64);
        let mul32 = min_ns(200, 1, || {
            for _ in 0..STEPS {
                x32 *= r32;
            }
            x32 = black_box(x32).max(0.5);
        });
        let mul64 = min_ns(200, 1, || {
            for _ in 0..STEPS {
                x64 *= r64;
            }
            x64 = black_box(x64);
        });
        let add64 = min_ns(200, 1, || {
            for _ in 0..STEPS {
                s += t;
            }
            s = black_box(s);
        });
        (mul32 / STEPS as f64, mul64 / STEPS as f64, add64 / STEPS as f64)
    }

    fn sanitize(x: &mut [f32; N]) -> bool {
        let mut found = false;
        for v in x.iter_mut() {
            let fin = v.is_finite();
            found |= !fin;
            *v = if fin { *v } else { 0.0 };
        }
        found
    }

    /// One block's worth of everything that has to stay.
    struct Floor {
        io: [[f32; N]; 2],
        side: [[f32; N]; 2],
        /// pre L/R, sidechain L/R, post L/R; 64 divides the ring, so no write wraps.
        rings: Vec<Box<[f32; RING]>>,
        write: usize,
        release: f32,
        hold: [f32; 2],
        /// What the editor reads: input peak and sum, output block peak and sum, per channel.
        meters: [f64; 8],
        coef: [[float64x2_t; 5]; 3],
        state: [[float64x2_t; 2]; 3],
    }

    impl Floor {
        #[target_feature(enable = "neon")]
        fn new() -> Self {
            let tone = |i: usize, c: usize| (((i * 7 + c * 3) as f32) * 0.05).sin() * 0.5;
            // A bell at 0 dB from the textbook biquad formulas: the arithmetic runs whatever the values are.
            let bell = |f: f64| {
                let w = std::f64::consts::TAU * f / 48_000.0;
                let alpha = w.sin() / 2.0;
                let a0 = 1.0 + alpha;
                [1.0, -2.0 * w.cos() / a0, (1.0 - alpha) / a0, -2.0 * w.cos() / a0, (1.0 - alpha) / a0].map(|c| vdupq_n_f64(c))
            };
            Self {
                io: std::array::from_fn(|c| std::array::from_fn(|i| tone(i, c))),
                side: std::array::from_fn(|c| std::array::from_fn(|i| tone(i + 11, c))),
                rings: (0..6).map(|_| Box::new([0.0; RING])).collect(),
                write: 0,
                release: 0.1f64.powf(1.0 / (0.35 * 48_000.0)) as f32,
                hold: [0.0; 2],
                meters: [0.0; 8],
                coef: [bell(60.0), bell(105.0), bell(183.75)],
                state: [[vdupq_n_f64(0.0); 2]; 3],
            }
        }

        /// The default's three bells, both channels as the two lanes of one register and all three
        /// stages per sample: the plugin's operations in the plugin's order, with no FMA.
        #[target_feature(enable = "neon")]
        fn bells(&mut self) {
            let [l, r] = &mut self.io;
            for (a, b) in l.iter_mut().zip(r.iter_mut()) {
                let mut x = vcvt_f64_f32(vset_lane_f32::<1>(*b, vdup_n_f32(*a)));
                for (c, z) in self.coef.iter().zip(self.state.iter_mut()) {
                    let out = vaddq_f64(vmulq_f64(x, c[0]), z[0]);
                    z[0] = vaddq_f64(vsubq_f64(vmulq_f64(x, c[1]), vmulq_f64(out, c[3])), z[1]);
                    z[1] = vsubq_f64(vmulq_f64(x, c[2]), vmulq_f64(out, c[4]));
                    x = out;
                }
                let y = vcvt_f32_f64(x);
                (*a, *b) = (vget_lane_f32::<0>(y), vget_lane_f32::<1>(y));
            }
        }

        #[target_feature(enable = "neon")]
        fn block(&mut self, with_bells: bool) {
            let mut bad = sanitize(&mut self.io[0]) | sanitize(&mut self.io[1]);
            let (mut peak, mut sum) = ([0.0f32; 2], [0.0f64; 2]);
            for (&a, &b) in self.io[0].iter().zip(&self.io[1]) {
                peak = [peak[0].max(a.abs()), peak[1].max(b.abs())];
                sum = [sum[0] + a as f64 * a as f64, sum[1] + b as f64 * b as f64];
            }
            self.meters[..4].copy_from_slice(&[peak[0] as f64, peak[1] as f64, sum[0], sum[1]]);
            let w = self.write;
            for (k, x) in [&self.io[0], &self.io[1], &self.side[0], &self.side[1]].into_iter().enumerate() {
                self.rings[k][w..w + N].copy_from_slice(x);
            }
            if with_bells {
                self.bells();
            }
            bad |= sanitize(&mut self.io[0]) | sanitize(&mut self.io[1]);
            // The peak hold folded per eight samples, as the plugin does it.
            let (release, mut state) = (self.release, self.hold);
            let (mut peak, mut sum) = ([0.0f32; 2], [0.0f64; 2]);
            for (a, b) in self.io[0].as_chunks::<8>().0.iter().zip(self.io[1].as_chunks::<8>().0) {
                let mut hold = [0.0f32; 2];
                for k in 0..8 {
                    let m = [a[k].abs(), b[k].abs()];
                    peak = [peak[0].max(m[0]), peak[1].max(m[1])];
                    hold = [m[0].max(hold[0] * release), m[1].max(hold[1] * release)];
                    sum = [sum[0] + a[k] as f64 * a[k] as f64, sum[1] + b[k] as f64 * b[k] as f64];
                }
                for c in 0..2 {
                    let mut decayed = state[c];
                    for _ in 0..8 {
                        decayed *= release;
                    }
                    state[c] = hold[c].max(decayed);
                }
            }
            self.hold = state;
            self.meters[4..].copy_from_slice(&[peak[0] as f64, peak[1] as f64, sum[0], sum[1]]);
            for k in 0..2 {
                self.rings[4 + k][w..w + N].copy_from_slice(&self.io[k]);
            }
            self.write = (w + N) % RING;
            black_box((&self.meters, &self.hold, bad));
        }
    }

    fn xorshift(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    /// States whose 63 rounded decays differ from one multiply by release^63 (rounded once).
    fn decay_shortcut_differs(release: f32, states: usize) -> usize {
        let power = (release as f64).powi(63) as f32;
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        (0..states)
            .filter(|_| {
                let s = (xorshift(&mut seed) % 1_000_000) as f32 / 1_000_000.0 + 1.0e-3;
                let mut chain = s;
                for _ in 0..63 {
                    chain *= release;
                }
                chain.to_bits() != (s * power).to_bits()
            })
            .count()
    }

    /// Blocks of audio (at -0, -20, -40 or -60 dB) whose sum of squares added in order differs
    /// from two interleaved sums.
    fn sum_order_differs(blocks: usize) -> usize {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        (0..blocks)
            .filter(|_| {
                let level = [1.0, 0.1, 0.01, 0.001][(xorshift(&mut seed) % 4) as usize] * 0.987_654_3;
                let x: Vec<f64> = (0..N).map(|_| (((xorshift(&mut seed) % 2_000_001) as f32 / 1_000_000.0 - 1.0) * level) as f64).collect();
                let in_order = x.iter().fold(0.0, |s, v| s + v * v);
                let (even, odd) = x.chunks(2).fold((0.0, 0.0), |(e, o), p| (e + p[0] * p[0], o + p[1] * p[1]));
                in_order.to_bits() != (even + odd).to_bits()
            })
            .count()
    }

    /// The bench's main input at 48 kHz (golden.rs `input` and `noise`, without NaN).
    fn bench_input(t: usize, c: usize) -> f32 {
        let mut x = 0x5EED ^ (t as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((c as u64 + 1) << 56);
        x ^= x >> 33;
        x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        x ^= x >> 33;
        x = x.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
        x ^= x >> 33;
        let n = (x >> 40) as f32 / (1u64 << 23) as f32 - 1.0;
        let sec = t as f64 / 48_000.0;
        match (t / 9600) % 7 {
            0 => 0.25 * n,
            1 => (0.5 * (std::f64::consts::TAU * 40.0 * (sec * 3.0).exp()).sin()) as f32 * if c == 0 { 1.0 } else { 0.7 },
            2 => if t % 997 < 2 { 0.9 } else { 0.0 },
            3 => 0.0,
            4 => 0.95 * n.signum() * n.abs().sqrt(),
            5 => 1.0e-4 * n,
            _ => (0.3 * (std::f64::consts::TAU * 1000.0 * sec).sin()) as f32 + 0.05 * n,
        }
    }

    /// The median, over the bench's 1000 timed blocks (after 100 warm-up blocks), of the fewest
    /// dependent multiplies a block's stored peak hold needs even if an oracle named the term that
    /// sets it: the state decays 64 times, the level of sample k 63 - k times, and the stored value
    /// is the largest of them, rounding included. Data-dependent shortcuts cannot beat this.
    fn peak_hold_chain_median(release: f32) -> usize {
        let mut state = [0.0f32; 2];
        let mut need = Vec::new();
        for block in 0..1100 {
            let mut d = 0;
            for (c, s) in state.iter_mut().enumerate() {
                let m: Vec<f32> = (0..N).map(|i| bench_input(block * N + i, c).abs()).collect();
                let decay = |mut x: f32, times: usize| {
                    for _ in 0..times {
                        x *= release;
                    }
                    x
                };
                let end = m.iter().fold(*s, |st, &v| v.max(st * release));
                let fewest = (0..N).map(|k| (N - 1 - k, m[k])).chain([(N, *s)]).filter(|&(t, x)| decay(x, t).to_bits() == end.to_bits()).map(|(t, _)| t).min();
                d = d.max(fewest.unwrap_or(N));
                *s = end;
            }
            if block >= 100 {
                need.push(d);
            }
        }
        need.sort_unstable();
        need[need.len() / 2]
    }

    fn baseline(path: &str, key: &str) -> Option<f64> {
        let text = std::fs::read_to_string(path).ok()?;
        text.lines().find_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            (w.len() >= 3 && format!("{} {}", w[0], w[1]) == key).then(|| w[2].parse::<f64>().ok()).flatten()
        })
    }

    #[target_feature(enable = "neon")]
    pub fn run() {
        let _ftz = openplugin::core::DenormalGuard::new(); // as the plugin runs
        let args: Vec<String> = std::env::args().collect();
        let base = args.iter().position(|a| a == "--bench-baseline").and_then(|i| args.get(i + 1)).cloned();
        let pct = |ns: f64| ns / PERIOD_NS * 100.0;

        let measured = f64_ops_per_ns();
        let (mul32, mul64, add64) = latencies();
        // A busy machine can hand the throughput run a slower core: never take less than four
        // 2-lane pipes at the clock the 3-cycle f64 add latency gives.
        let peak = measured.max(8.0 * 3.0 / add64);
        println!("machine (minimum over runs, flush-to-zero on as in the plugin)");
        println!("  f64 throughput         {measured:>8.2} ops/ns   16 independent 2-lane chains, multiplies and adds (used: {peak:.2})");
        println!("  f32 multiply latency   {mul32:>8.3} ns       a chain where each operation waits for the last");
        println!("  f64 multiply latency   {mul64:>8.3} ns");
        println!("  f64 add latency        {add64:>8.3} ns");

        // The output peak hold applies 63 rounded multiplies to the first sample's level before
        // it reaches the stored meter, and the f64 sums add 63 times in order.
        let meter_chain = 63.0 * mul32;
        let sum_chain = 63.0 * add64;
        let mut f = Floor::new();
        let oracle = peak_hold_chain_median(f.release);
        let meter_oracle = oracle as f64 * mul32;
        // One stage's state goes through an add, a multiply, a subtract and an add per sample;
        // stages and channels run side by side, samples cannot.
        let bell_chain = 63.0 * (3.0 * add64 + mul64);
        let bell_ops = 3.0 * 64.0 * 2.0 * 9.0 / peak;
        let default_bound = meter_oracle.max(bell_chain).max(bell_ops);
        println!("lower bounds for one block (64 frames at 48 kHz = {PERIOD_NS:.0} ns)");
        println!("  peak hold: 63 dependent f32 multiplies       {meter_chain:>8.1} ns {:>8.4} %", pct(meter_chain));
        println!("  ... on the bench input, even with an oracle  {meter_oracle:>8.1} ns {:>8.4} %   median block needs {oracle} multiplies", pct(meter_oracle));
        println!("  sums of squares: 63 dependent f64 adds       {sum_chain:>8.1} ns {:>8.4} %", pct(sum_chain));
        println!("  3 bells x 64 x 2 lanes x 9 f64 ops at peak   {bell_ops:>8.1} ns {:>8.4} %", pct(bell_ops));
        println!("  bell state: 63 x (3 adds + 1 multiply)       {bell_chain:>8.1} ns {:>8.4} %", pct(bell_chain));

        let idle = min_ns(300, 1000, || f.block(false));
        let default = min_ns(300, 1000, || f.block(true));
        println!("floor kernels: all the work that has to stay, done once per block");
        println!("  idle                                         {idle:>8.1} ns {:>8.4} %", pct(idle));
        println!("  default                                      {default:>8.1} ns {:>8.4} %", pct(default));

        let states = 100_000;
        let blocks = 100_000;
        println!("perturbation");
        println!("  peak hold, 63 rounded decays vs one multiply by release^63: {} of {states} states differ", decay_shortcut_differs(f.release, states));
        println!("  sum of squares in order vs two interleaved sums: {} of {blocks} blocks differ", sum_order_differs(blocks));

        if let Some(path) = base {
            // The peak-hold bound alone holds even if the bells could be skipped.
            println!("largest speed-up left (baseline from {path})");
            let rows = [("default 64", "", default_bound, default), ("default 64", " (bells skipped)", meter_oracle, idle), ("idle 64", "", meter_oracle, idle)];
            for (key, note, bound, kernel) in rows {
                if let Some(b) = baseline(&path, key) {
                    let b = b * 100.0;
                    println!("  {key}{note}: baseline {b:.4} %, bound {:.4} % -> at most {:.0}x, floor kernel {:.4} % -> {:.0}x", pct(bound), b / pct(bound), pct(kernel), b / pct(kernel));
                }
            }
        }
    }
}
