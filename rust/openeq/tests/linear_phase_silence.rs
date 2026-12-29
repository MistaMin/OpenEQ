//! Linear phase: a brickwall high cut with a negative phase must give audio, not silence.

use openeq::OpenEQ;
use openplugin::prelude::*;

/// 200 blocks of noise. Returns (every sample finite, peak and nonzero count over the last 100 blocks).
fn render_tail(plugin: &mut OpenEQ) -> (bool, f32, usize) {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let (mut finite, mut peak, mut nonzero) = (true, 0f32, 0usize);
    for block in 0..200 {
        let mut buffers = vec![vec![0f32; 512]; 2];
        for s in buffers.iter_mut().flatten() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *s = (seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
        }
        let mut io: Vec<&mut [f32]> = buffers.iter_mut().map(|c| c.as_mut_slice()).collect();
        plugin.process(&mut io, 512);
        if block >= 100 {
            let out = buffers.concat();
            finite &= out.iter().all(|s| s.is_finite());
            peak = out.iter().fold(peak, |p, s| p.max(s.abs()));
            nonzero += out.iter().filter(|s| **s != 0.0).count();
        }
    }
    (finite, peak, nonzero)
}

#[test]
fn a_brickwall_high_cut_with_a_negative_phase_is_not_silent() {
    let mut plugin = OpenEQ::default();
    plugin.set_param("processingMode", 1.0); // linear phase
    plugin.set_param("b1_type", 14.0); // Band 2: BrickwallHighCut
    plugin.set_param("b1_phase", -0.76);
    plugin.prepare(48000.0, 512, 2);
    plugin.reset();
    let start = std::time::Instant::now();
    while !plugin.kernel_designs_settled() && start.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let (finite, peak, nonzero) = render_tail(&mut plugin);
    assert!(finite, "a non-finite sample reached the output");
    assert!(peak > 1.0e-3, "silent: peak {peak}, {nonzero} of 102400 samples nonzero");
}
