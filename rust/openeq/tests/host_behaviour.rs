//! ST-9: host behaviour the conformance kit does not drive.

use openeq::OpenEQ;
use openplugin::prelude::*;

fn stereo(frames: usize, value: f32) -> Vec<Vec<f32>> {
    vec![vec![value; frames]; 2]
}

fn run(plugin: &mut OpenEQ, buffers: &mut [Vec<f32>], frames: usize) {
    let mut io: Vec<&mut [f32]> = buffers.iter_mut().map(|c| c.as_mut_slice()).collect();
    plugin.process(&mut io, frames);
}

fn finite(buffers: &[Vec<f32>]) -> bool {
    buffers.iter().flatten().all(|s| s.is_finite())
}

#[test]
fn process_before_prepare_is_defined() {
    let mut plugin = OpenEQ::default();
    let mut buffers = stereo(64, 0.5);
    run(&mut plugin, &mut buffers, 64);
    assert!(finite(&buffers));
}

#[test]
fn a_rate_change_without_a_reset_keeps_working() {
    let mut plugin = OpenEQ::default();
    plugin.prepare(44100.0, 512, 2);
    run(&mut plugin, &mut stereo(512, 0.25), 512);
    plugin.prepare(96000.0, 512, 2); // a device switch: no reset in between
    for _ in 0..200 {
        let mut buffers = stereo(512, 0.25);
        run(&mut plugin, &mut buffers, 512);
        assert!(finite(&buffers));
    }
}

#[test]
fn every_frame_count_up_to_the_buffer_length_works() {
    let mut plugin = OpenEQ::default();
    plugin.prepare(48000.0, 512, 2);
    for frames in [1usize, 2, 3, 7, 64, 333, 511, 512] {
        let mut buffers = stereo(512, 0.1);
        run(&mut plugin, &mut buffers, frames);
        assert!(finite(&buffers), "frames = {frames}");
    }
}

/// 40 blocks after a click in the first sample, the left channel.
fn click(plugin: &mut OpenEQ) -> Vec<f32> {
    let mut out = Vec::new();
    for block in 0..40 {
        let mut buffers = stereo(512, 0.0);
        if block == 0 {
            buffers.iter_mut().for_each(|c| c[0] = 0.5);
        }
        run(plugin, &mut buffers, 512);
        out.append(&mut buffers[0]);
    }
    out
}

/// Render Quality gives an offline pass another latency than playback. Hosts such as REAPER switch a
/// running instance to offline and back without a new `prepare`: the latency must be right before the
/// first block, the first sample of the pass must be heard, and the pass must start with the EQ's
/// curve, not flat until the new kernel is designed.
#[test]
fn a_render_quality_of_its_own_keeps_the_start_of_the_render() {
    let largest = |x: &[f32]| (0..x.len()).max_by(|&a, &b| x[a].abs().total_cmp(&x[b].abs())).unwrap();
    for (render_quality, half_kernel) in [(1.0, 1024), (2.0, 2048), (3.0, 4096), (4.0, 8192)] {
        let mut plugin = OpenEQ::default();
        plugin.set_param("processingMode", 1.0);
        plugin.set_param("renderQuality", render_quality);
        plugin.set_param("b0_gain", 18.0);
        plugin.prepare(48000.0, 512, 2);
        plugin.reset();
        assert_eq!((largest(&click(&mut plugin)), plugin.latency()), (2048, 2048), "playback uses its own quality");
        for pass in 1..=2 {
            for (offline, latency) in [(true, half_kernel), (false, 2048)] {
                let at = format!("Render Quality {render_quality}, pass {pass}, offline {offline}");
                plugin.set_offline(offline);
                assert_eq!(plugin.latency(), latency, "{at}");
                plugin.reset();
                let first = click(&mut plugin);
                assert_eq!(largest(&first), latency, "{at}");
                assert!((first[latency] - 0.5).abs() < 0.01, "{at}: level {}", first[latency]);
                if offline {
                    while !plugin.kernel_designs_settled() {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    plugin.reset();
                    let settled = click(&mut plugin);
                    let off = first.iter().zip(&settled).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
                    assert!(off < 1e-4, "{at}: starts {off} away from the EQ's curve");
                }
            }
        }
    }
}

/// The envelopes of a dynamic band are signal memory. A host that activates an instance again
/// sends a reset without a prepare, so the reset must leave none of the last render behind.
#[test]
fn a_reset_forgets_the_dynamics_envelopes() {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    };
    let frames = 9600;
    let input: Vec<Vec<f32>> = (0..2).map(|_| (0..frames).map(|_| 0.5 * next()).collect()).collect();
    let mut plugin = OpenEQ::default();
    plugin.set_param("b0_dynOn", 1.0);
    plugin.set_param("b0_dynAboveOn", 1.0);
    plugin.set_param("b0_dynBelowOn", 1.0);
    plugin.set_param("b0_dynThresh", -60.0); // the detector stays above it, so the envelope always acts
    plugin.set_param("b0_gain", -12.0);
    plugin.prepare(48000.0, 512, 2); // the values are settled here, so the first render does not glide
    let render = |plugin: &mut OpenEQ| {
        let mut buffers = input.clone();
        for start in (0..frames).step_by(512) {
            let n = 512.min(frames - start);
            let mut io: Vec<&mut [f32]> = buffers.iter_mut().map(|c| &mut c[start..start + n]).collect();
            plugin.process(&mut io, n);
        }
        buffers
    };
    let first = render(&mut plugin);
    plugin.reset();
    let second = render(&mut plugin);
    assert!(first == second, "a reset kept the envelopes of the render before it");
}

/// The LV2 shell's activation of a restored session: a load before `prepare`, `prepare`, the load
/// again, then `reset`. Its first blocks must be those of a fresh instance with the same controls.
#[test]
fn a_restored_session_starts_as_a_fresh_one() {
    let set = |p: &mut OpenEQ| {
        p.set_param("processingMode", 0.0);
        p.set_param("b0_splitOn", 1.0);
        p.set_param("b0_gain", 6.0);
    };
    let mut source = OpenEQ::default();
    set(&mut source);
    source.prepare(48000.0, 512, 2);
    let state = source.save_state().expect("a state");
    let mut restored = OpenEQ::default();
    assert!(restored.load_state(&state));
    restored.prepare(48000.0, 512, 2);
    assert!(restored.load_state(&state));
    restored.reset();
    let mut fresh = OpenEQ::default();
    set(&mut fresh);
    fresh.prepare(48000.0, 512, 2);
    fresh.reset();
    let bits = |x: Vec<f32>| x.into_iter().map(f32::to_bits).collect::<Vec<u32>>();
    assert_eq!(bits(click(&mut restored)), bits(click(&mut fresh)), "the restored first blocks differ from a fresh instance");
}

fn settle(plugin: &OpenEQ) {
    while !plugin.kernel_designs_settled() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// How far a click rendered now is from the same click once every kernel is designed.
fn distance_from_the_curve(plugin: &mut OpenEQ) -> f32 {
    let first = click(plugin);
    settle(plugin);
    plugin.reset();
    let settled = click(plugin);
    first.iter().zip(&settled).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max)
}

/// Render Quality equal to playback's (2), and the default, which follows playback (0): going offline
/// changes no quality. The test hook holds the kernel of `prepare` until just before that, as a
/// loaded machine would.
#[test]
fn an_offline_pass_waits_for_a_kernel_still_in_design() {
    for render_quality in [2.0, 0.0] {
        let mut plugin = OpenEQ::default();
        plugin.set_param("processingMode", 1.0);
        plugin.set_param("renderQuality", render_quality);
        plugin.set_param("b0_gain", 18.0);
        plugin.hold_kernel_designs(true);
        plugin.prepare(48000.0, 512, 2);
        plugin.reset();
        click(&mut plugin);
        assert!(!plugin.kernel_designs_settled(), "the hook did not hold the design");
        plugin.hold_kernel_designs(false);
        plugin.set_offline(true);
        plugin.reset();
        let off = distance_from_the_curve(&mut plugin);
        assert!(off < 1e-4, "Render Quality {render_quality}: starts {off} away from the EQ's curve");
    }
}

/// The other order of calls: offline first, then `prepare`, then the first block at once.
#[test]
fn an_offline_pass_right_after_prepare_waits_too() {
    let mut plugin = OpenEQ::default();
    plugin.set_param("processingMode", 1.0);
    plugin.set_param("b0_gain", 18.0);
    plugin.hold_kernel_designs(true);
    plugin.set_offline(true);
    plugin.prepare(48000.0, 512, 2);
    plugin.reset();
    plugin.hold_kernel_designs(false);
    let off = distance_from_the_curve(&mut plugin);
    assert!(off < 1e-4, "starts {off} away from the EQ's curve");
}

/// No test hook: a new instance, prepared for an offline pass and run at once, as a host bounces.
#[test]
fn a_new_instance_rendered_at_once_starts_with_the_curve() {
    for offline_first in [true, false] {
        let mut plugin = OpenEQ::default();
        plugin.set_param("processingMode", 1.0);
        plugin.set_param("b0_gain", 18.0);
        if offline_first {
            plugin.set_offline(true);
        }
        plugin.prepare(48000.0, 512, 2);
        if !offline_first {
            plugin.set_offline(true);
        }
        plugin.reset();
        let off = distance_from_the_curve(&mut plugin);
        assert!(off < 1e-4, "offline before prepare {offline_first}: starts {off} away from the EQ's curve");
    }
}

/// The EQ is set after `prepare` (a session restored, a knob moved while stopped), then the host
/// renders offline: the first block asks for the kernel itself.
#[test]
fn a_setting_made_before_the_offline_pass_is_heard_from_its_start() {
    for render_quality in [0.0, 2.0, 3.0] {
        let mut plugin = OpenEQ::default();
        plugin.set_param("processingMode", 1.0);
        plugin.set_param("renderQuality", render_quality);
        plugin.prepare(48000.0, 512, 2);
        settle(&plugin);
        plugin.set_param("b0_gain", 18.0);
        plugin.set_offline(true);
        plugin.reset();
        let off = distance_from_the_curve(&mut plugin);
        assert!(off < 1e-4, "Render Quality {render_quality}: starts {off} away from the EQ's curve");
    }
}

/// Each block asks for a new kernel, which takes longer to design than the block to run: were the
/// block to wait, every kernel would be done when it returns.
#[test]
fn a_realtime_block_never_waits_for_a_kernel() {
    let mut plugin = OpenEQ::default();
    plugin.set_param("processingMode", 1.0);
    plugin.prepare(48000.0, 64, 2);
    let mut ran_ahead = false;
    for block in 0..200 {
        plugin.set_param("b0_gain", 1.0 + (block % 10) as f32);
        run(&mut plugin, &mut stereo(64, 0.1), 64);
        ran_ahead |= !plugin.kernel_designs_settled();
    }
    assert!(ran_ahead, "every block waited for its kernel");
}
