//! Optional output colour (port of Source/Saturator.h): an odd tanh with unity small-signal gain,
//! run at 16x between the harmonics' two short filters, inside a 2x. Drive 0 is a bypass. The 2x
//! filters are the SDK's minimum-phase half-band.

use super::halfband::Halfband;
use super::harmonics::{Grid, DOWN, FINE, UP};

#[derive(Default)]
pub struct Saturator {
    up: [Option<Halfband>; 2],
    down: [Option<Halfband>; 2],
    grid: Grid,
    /// At 2x, per channel: the `UP - 1` samples before the block, then the block's.
    over: [Vec<f32>; 2],
    /// The curve's points for each of them, `DOWN - 1` earlier samples first.
    points: [Vec<[f32; FINE]>; 2],
    latency: usize,
}

impl Saturator {
    /// Allocates.
    pub fn prepare(&mut self, sample_rate: f64, max_block: usize) {
        let sr = if sample_rate > 0.0 { sample_rate } else { 44100.0 };
        let design = || Halfband::design(sr, 0.45 * sr, 80.0);
        self.up = [design(), design()];
        self.down = [design(), design()];
        self.grid = Grid::new();
        let room = 2 * max_block.max(1);
        self.over = std::array::from_fn(|_| vec![0.0; UP - 1 + room]);
        self.points = std::array::from_fn(|_| vec![[0.0; FINE]; DOWN - 1 + room]);
        // Up and down each delay the passband; report the round trip at 1 kHz, rounded.
        self.latency = self.up[0].as_ref().map(|f| (2.0 * f.group_delay_base_samples(1000.0, sr)).round() as usize + Grid::DELAY / 2).unwrap_or(0);
    }

    pub fn latency_samples(&self) -> usize {
        self.latency
    }

    pub fn process(&mut self, channels: &mut [&mut [f32]], drive: f32) {
        if drive <= 1.0e-4 {
            return;
        }
        let k = 1.0 + drive.clamp(0.0, 1.0) * 8.0;
        for (ch, data) in channels.iter_mut().enumerate().take(2) {
            let (over, points) = (&mut self.over[ch], &mut self.points[ch]);
            let n = data.len().min((over.len() - (UP - 1)) / 2);
            let (Some(up), Some(down)) = (self.up[ch].as_mut(), self.down[ch].as_mut()) else { continue };
            up.upsample_2x(&data[..n], &mut over[UP - 1..UP - 1 + 2 * n]);
            for (x, p) in over[..UP - 1 + 2 * n].windows(UP).zip(&mut points[DOWN - 1..]) {
                *p = self.grid.points(x).map(|v| (k * v).tanh() / k);
            }
            over.copy_within(2 * n..2 * n + UP - 1, 0);
            for (p, v) in points[..DOWN - 1 + 2 * n].windows(DOWN).zip(&mut over[UP - 1..]) {
                *v = self.grid.mean(p);
            }
            points.copy_within(2 * n..2 * n + DOWN - 1, 0);
            down.downsample_2x(&over[UP - 1..UP - 1 + 2 * n], &mut data[..n]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const SR: f64 = 48000.0;

    fn driven(freq: f64, amp: f64, drive: f32) -> Vec<f32> {
        let mut s = Saturator::default();
        s.prepare(SR, 64);
        let mut x: Vec<f32> = (0..9600).map(|i| (amp * (TAU * freq * i as f64 / SR).sin()) as f32).collect();
        x.chunks_mut(64).for_each(|c| s.process(&mut [c], drive));
        x.split_off(4800)
    }

    /// The level of `freq`, a whole number of 10 Hz.
    fn level(x: &[f32], freq: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in x.iter().enumerate() {
            let (s, c) = (TAU * freq * i as f64 / SR).sin_cos();
            re += v as f64 * c;
            im += v as f64 * s;
        }
        2.0 * re.hypot(im) / x.len() as f64
    }

    fn db(v: f64) -> f64 {
        20.0 * v.max(1.0e-12).log10()
    }

    #[test]
    fn false_notes_stay_low() {
        for drive in [0.1, 0.3, 1.0] {
            for freq in [1010.0, 3010.0, 5010.0, 7010.0, 9010.0, 11010.0, 13010.0, 15010.0, 17010.0, 19010.0] {
                let out = driven(freq, 0.89, drive);
                let notes = (2..2000).map(|b| b as f64 * 10.0).filter(|f| (f / freq).fract() != 0.0);
                let worst = db(notes.map(|f| level(&out, f)).fold(0.0, f64::max) / level(&out, freq));
                println!("drive {drive} {freq:>6} Hz {worst:>7.1} dB, tone {:.3} dB", db(level(&out, freq)));
                assert!(worst < -70.0, "drive {drive}, {freq} Hz: a false note at {worst} dB");
            }
        }
    }

    #[test]
    fn a_quiet_signal_passes_unchanged() {
        for freq in [100.0, 1000.0, 10000.0, 15000.0, 18000.0, 20000.0] {
            let gain = db(level(&driven(freq, 1.0e-3, 0.5), freq) / 1.0e-3);
            println!("quiet {freq:>6} Hz {gain:>8.4} dB");
            assert!(gain.abs() < 0.05, "{freq} Hz: {gain} dB");
        }
    }
}
