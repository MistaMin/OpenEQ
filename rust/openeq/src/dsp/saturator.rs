//! Optional output colour (port of Source/Saturator.h): an odd tanh with unity small-signal gain,
//! run at 2x. Drive 0 is a bypass. The 2x filters are the SDK's minimum-phase half-band.

use openplugin::dsp::MinPhaseHalfband;

#[derive(Default)]
pub struct Saturator {
    up: [Option<MinPhaseHalfband>; 2],
    down: [Option<MinPhaseHalfband>; 2],
    over: Vec<f32>,
    latency: usize,
}

impl Saturator {
    /// Allocates.
    pub fn prepare(&mut self, sample_rate: f64, max_block: usize) {
        let sr = if sample_rate > 0.0 { sample_rate } else { 44100.0 };
        let design = || MinPhaseHalfband::design(sr, 0.45 * sr, 80.0).ok();
        self.up = [design(), design()];
        self.down = [design(), design()];
        self.over = vec![0.0; 2 * max_block.max(1)];
        // Up and down each delay the passband; report the round trip at 1 kHz, rounded.
        self.latency = self.up[0].as_ref().map(|f| (2.0 * f.group_delay_base_samples(1000.0, sr)).round() as usize).unwrap_or(0);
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
            let n = data.len().min(self.over.len() / 2);
            let (Some(up), Some(down)) = (self.up[ch].as_mut(), self.down[ch].as_mut()) else { continue };
            let over = &mut self.over[..2 * n];
            up.upsample_2x(&data[..n], over);
            for v in over.iter_mut() {
                *v = (k * *v).tanh() / k;
            }
            down.downsample_2x(over, &mut data[..n]);
        }
    }
}
