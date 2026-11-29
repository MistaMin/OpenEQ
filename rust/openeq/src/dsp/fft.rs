//! Complex FFT with the JUCE build's conventions: forward unscaled, inverse scaled by 1/N.
//! Plans and scratch are made in `new` (allocates); `forward` and `inverse` do not allocate.

use rustfft::num_complex::Complex32;
use rustfft::{Fft as RFft, FftPlanner};
use std::sync::Arc;

pub type Cf = Complex32;

pub struct Fft {
    n: usize,
    fwd: Arc<dyn RFft<f32>>,
    inv: Arc<dyn RFft<f32>>,
    scratch: Vec<Cf>,
}

impl Fft {
    pub fn new(order: u32) -> Self {
        let n = 1usize << order;
        let mut planner = FftPlanner::new();
        let fwd = planner.plan_fft_forward(n);
        let inv = planner.plan_fft_inverse(n);
        let len = fwd.get_inplace_scratch_len().max(inv.get_inplace_scratch_len());
        Self { n, fwd, inv, scratch: vec![Cf::default(); len] }
    }
    pub fn size(&self) -> usize {
        self.n
    }
    /// In place, unscaled.
    pub fn forward(&mut self, data: &mut [Cf]) {
        self.fwd.process_with_scratch(&mut data[..self.n], &mut self.scratch);
    }
    /// In place, scaled by 1/N.
    pub fn inverse(&mut self, data: &mut [Cf]) {
        self.inv.process_with_scratch(&mut data[..self.n], &mut self.scratch);
        let s = 1.0 / self.n as f32;
        for v in &mut data[..self.n] {
            *v *= s;
        }
    }
}
