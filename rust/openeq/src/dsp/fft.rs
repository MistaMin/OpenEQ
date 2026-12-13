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
        let len = [fwd.get_inplace_scratch_len(), inv.get_inplace_scratch_len(), fwd.get_immutable_scratch_len(), inv.get_immutable_scratch_len()].into_iter().max().unwrap_or(0);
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
        let s = self.inverse_scale();
        for v in &mut data[..self.n] {
            *v *= s;
        }
    }
    /// The factor `inverse` applies.
    pub fn inverse_scale(&self) -> f32 {
        1.0 / self.n as f32
    }
    /// `forward` from `input` into `output`; `input` is left as it is.
    pub fn forward_into(&mut self, input: &[Cf], output: &mut [Cf]) {
        run_into(&*self.fwd, &mut self.scratch, &input[..self.n], &mut output[..self.n]);
    }
    /// `inverse` from `input` into `output` without the 1/N scaling (see `inverse_scale`).
    pub fn inverse_unscaled_into(&mut self, input: &[Cf], output: &mut [Cf]) {
        run_into(&*self.inv, &mut self.scratch, &input[..self.n], &mut output[..self.n]);
    }
}

fn run_into(plan: &dyn RFft<f32>, scratch: &mut [Cf], input: &[Cf], output: &mut [Cf]) {
    // On aarch64 the in-place call is this same routine followed by a copy back from scratch, so
    // the result is bit-identical; elsewhere keep the in-place call the engines were built on.
    #[cfg(target_arch = "aarch64")]
    plan.process_immutable_with_scratch(input, output, scratch);
    #[cfg(not(target_arch = "aarch64"))]
    {
        output.copy_from_slice(input);
        plan.process_with_scratch(output, scratch);
    }
}
