//! 2x half-bands: the SDK's minimum-phase one (`openplugin::dsp::MinPhaseHalfband`) with bit-identical
//! output, and a linear-phase one. Computed LANES outputs at a time: every output is still its own
//! sum taken in tap order from -0.0 (what `Iterator::sum` does), so only independent sums share a vector, never one sum.

use openplugin::dsp::{design_kaiser, fir_group_delay, FirKind, MinPhaseHalfband};

const LANES: usize = 16;
/// Input samples per pass; longer calls run in passes (an FIR's output only depends on history).
const PIECE: usize = 1024;
/// 105 taps at the doubled rate, once up and once down.
pub const LINEAR_LATENCY: usize = 52;

#[derive(Clone, Debug)]
pub struct Halfband {
    taps: Vec<f32>,
    even: Vec<f32>,
    odd: Vec<f32>,
    /// Upsampler input: the k - 1 previous samples, then the current pass.
    up: Vec<f32>,
    /// Downsampler even phase: the k - 1 previous samples, then the current pass.
    down_even: Vec<f32>,
    /// Downsampler odd phase: the k previous samples, then the current pass.
    down_odd: Vec<f32>,
}

impl Halfband {
    /// `MinPhaseHalfband::design`. Allocates.
    pub fn design(sample_rate: f64, passband_hz: f64, stopband_db: f64) -> Option<Self> {
        Some(Self::from_taps(MinPhaseHalfband::design(sample_rate, passband_hz, stopband_db).ok()?.taps().to_vec()))
    }

    /// A linear-phase filter, flat to 0.45 of the base rate. Up and down together delay by
    /// `LINEAR_LATENCY` base samples at every frequency and rate. Allocates.
    pub fn linear(sample_rate: f64) -> Option<Self> {
        let kind = FirKind::LowPass { cutoff_hz: 0.5 * sample_rate };
        Some(Self::from_taps(design_kaiser(kind, 2.0 * sample_rate, 82.0, 0.1 * sample_rate).ok()?))
    }

    fn from_taps(taps: Vec<f32>) -> Self {
        let k = taps.len().div_ceil(2);
        // The SDK pads the odd phase with a zero tap when the length is odd; that tap stays in the
        // sum (0 * x can still change a zero's sign).
        let (mut even, mut odd) = (vec![0.0; k], vec![0.0; k]);
        for (i, &t) in taps.iter().enumerate() {
            if i % 2 == 0 {
                even[i / 2] = t;
            } else {
                odd[i / 2] = t;
            }
        }
        let room = k + PIECE + LANES;
        Self { taps, even, odd, up: vec![0.0; room], down_even: vec![0.0; room], down_odd: vec![0.0; room] }
    }

    pub fn group_delay_base_samples(&self, freq_hz: f64, sample_rate: f64) -> f64 {
        fir_group_delay(&self.taps, freq_hz / (2.0 * sample_rate)) / 2.0
    }

    pub fn reset(&mut self) {
        for b in [&mut self.up, &mut self.down_even, &mut self.down_odd] {
            b.fill(0.0);
        }
    }

    /// Zero-stuff and filter, gain 2: `output[..2 * input.len()]`.
    pub fn upsample_2x(&mut self, input: &[f32], output: &mut [f32]) {
        let k = self.even.len();
        for (inp, out) in input.chunks(PIECE).zip(output.chunks_mut(2 * PIECE)) {
            let n = inp.len().min(out.len() / 2);
            self.up[k - 1..k - 1 + n].copy_from_slice(&inp[..n]);
            for i in (0..n).step_by(LANES) {
                let (e, o) = fir_pair(&self.even, &self.up, &self.odd, &self.up, k - 1 + i);
                for (l, (e, o)) in e.iter().zip(&o).enumerate().take(n - i) {
                    out[2 * (i + l)] = 2.0 * e;
                    out[2 * (i + l) + 1] = 2.0 * o;
                }
            }
            self.up.copy_within(n..n + k - 1, 0);
        }
    }

    /// Filter and decimate: `output[i]` from `oversampled[2 * i]` and `[2 * i + 1]`.
    pub fn downsample_2x(&mut self, oversampled: &[f32], output: &mut [f32]) {
        let k = self.even.len();
        for (inp, out) in oversampled.chunks(2 * PIECE).zip(output.chunks_mut(PIECE)) {
            let n = out.len().min(inp.len() / 2);
            for (i, &[e, o]) in inp.as_chunks::<2>().0.iter().take(n).enumerate() {
                self.down_even[k - 1 + i] = e;
                self.down_odd[k + i] = o;
            }
            for i in (0..n).step_by(LANES) {
                // Output i hears even samples up to i and odd samples up to i - 1.
                let (e, o) = fir_pair(&self.even, &self.down_even, &self.odd, &self.down_odd, k - 1 + i);
                for (l, y) in out[i..n.min(i + LANES)].iter_mut().enumerate() {
                    *y = e[l] + o[l];
                }
            }
            self.down_even.copy_within(n..n + k - 1, 0);
            self.down_odd.copy_within(n..n + k, 0);
        }
    }
}

/// For lanes l: `a · (xa[base + l], xa[base + l - 1], ...)` and the same for `b` over `xb`.
fn fir_pair(a: &[f32], xa: &[f32], b: &[f32], xb: &[f32], base: usize) -> ([f32; LANES], [f32; LANES]) {
    let mut ya = [-0.0f32; LANES];
    let mut yb = [-0.0f32; LANES];
    for (t, (&ta, &tb)) in a.iter().zip(b).enumerate() {
        let (wa, wb) = (&xa[base - t..base - t + LANES], &xb[base - t..base - t + LANES]);
        for (((pa, pb), &x), &y) in ya.iter_mut().zip(yb.iter_mut()).zip(wa).zip(wb) {
            *pa += ta * x;
            *pb += tb * y;
        }
    }
    (ya, yb)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|i| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                match i % 97 {
                    0..=9 => 0.0,
                    10..=14 => -0.0,
                    _ => (s >> 8) as f32 / (1u32 << 23) as f32 - 1.0,
                }
            })
            .collect()
    }

    #[test]
    fn matches_the_sdk_bit_for_bit() {
        for rate in [44100.0, 48000.0, 96000.0] {
            let mut sdk_up = MinPhaseHalfband::design(rate, 0.45 * rate, 80.0).unwrap();
            let mut sdk_down = sdk_up.clone();
            let mut up = Halfband::design(rate, 0.45 * rate, 80.0).unwrap();
            let mut down = up.clone();
            let x = signal(5000, rate as u32);
            let mut pos = 0;
            for (k, n) in [64, 1, 333, 7, 1024, 2048, 0, 512, 17].iter().cycle().enumerate() {
                if pos + n > x.len() || k > 40 {
                    break;
                }
                if k == 20 {
                    sdk_up.reset();
                    sdk_down.reset();
                    up.reset();
                    down.reset();
                }
                let inp = &x[pos..pos + n];
                let (mut o1, mut o2) = (vec![0.0f32; 2 * n], vec![0.0f32; 2 * n]);
                sdk_up.upsample_2x(inp, &mut o1);
                up.upsample_2x(inp, &mut o2);
                assert_eq!(o1.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), o2.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), "up, rate {rate}, call {k}");
                let (mut d1, mut d2) = (vec![0.0f32; *n], vec![0.0f32; *n]);
                sdk_down.downsample_2x(&o1, &mut d1);
                down.downsample_2x(&o1, &mut d2);
                assert_eq!(d1.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), d2.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), "down, rate {rate}, call {k}");
                pos += n;
            }
        }
    }
}
