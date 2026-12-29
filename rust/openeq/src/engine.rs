//! The audio path (port of Source/PluginProcessor.cpp, processing half). Everything is sized in
//! `prepare`; `process` does not allocate, lock or block.

use crate::dsp::dynamics::{gain_to_db, DynamicsEngine, Inputs, Mix, Settings as DynSettings};
use crate::dsp::eq_band::{ChainIo, EqBand, Link};
use crate::dsp::harmonics::{self, Harmonics, Range, Settings as HarmonicSettings};
use crate::dsp::linear_phase::{CurveRequest, LinearPhaseEngine, Target, kernel_length_for_order};
use crate::dsp::resonance::{Focus, ResonanceEngine, Settings as ResSettings, MAX_FOCUS};
use crate::dsp::response_model::{self as rm, DesignedBand, FilterType, GraphSnapshot, StereoMode, GRAPH_BAND_COUNT};
use crate::dsp::smooth::Smoothed;
use crate::dsp::split::{Settings as SplitSettings, SplitSeparator};
use crate::dsp::saturator::Saturator;
use crate::params::{band as bk, bp, g, hp, hp_out, NUM_BANDS};
use crate::shared::Shared;
use crate::dsp::halfband::Halfband;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FREQUENCY_RAMP: f64 = 0.025;
const GAIN_RAMP: f64 = 0.025;
const Q_RAMP: f64 = 0.025;
const BAND_BYPASS_RAMP: f64 = 0.015;
const GLOBAL_BYPASS_RAMP: f64 = 0.015;
const OUTPUT_RAMP: f64 = 0.020;
const WIDTH_RAMP: f64 = 0.020;
const CONTROL_INTERVAL: usize = 64;
const DELAY_CAPACITY: usize = 65536;
const LATENCY_FADE_SECONDS: f64 = 0.005;
pub const MAX_CHUNK: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct BandState {
    pub active: bool,
    pub solo: bool,
    pub dynamic: bool,
    pub ty: FilterType,
    pub stereo_mode: StereoMode,
    pub frequency: f32,
    pub gain_db: f32,
    pub q: f32,
    pub slope_db: i32,
    pub dyn_threshold_db: f32,
    pub dyn_range_db: f32,
    pub dyn_attack_ms: f32,
    pub dyn_release_ms: f32,
    pub shown: bool,
    pub dyn_action: i32,
    pub dyn_knee_db: f32,
    pub dyn_source: i32,
    pub dyn_relative: f32,
    pub dyn_lookahead_ms: f32,
    pub dyn_transient: f32,
    pub dyn_auto: bool,
    pub dyn_det_link: bool,
    pub dyn_det_freq: f32,
    pub dyn_det_q: f32,
    pub dyn_below_on: bool,
    pub dyn_below_range_db: f32,
    pub dyn_below_ratio: f32,
    pub dyn_above_on: bool,
    pub dyn_above_range_db: f32,
    pub dyn_above_ratio: f32,
    pub dyn_rel_free: bool,
    pub dyn_rel_freq: f32,
    pub dyn_rel_q: f32,
    pub dyn_rel_source: i32,
    pub pan: f32,
    pub split_on: bool,
    pub split_trans_db: f32,
    pub split_tail_db: f32,
    pub phase: f32,
    /// 0..1, 2nd to 5th.
    pub harmonics: [f32; 4],
}

/// Params::slopeIndexToDb.
pub fn slope_index_to_db(i: i32) -> i32 {
    [6, 12, 24, 36, 48, 72, 96][i.clamp(0, 6) as usize]
}

/// Params::slopeNormForCutDb.
pub fn slope_norm_for_cut_db(db: f32) -> f32 {
    let order = (db / 6.0).clamp(0.0, 16.0);
    if order <= 2.0 {
        order / 4.0
    } else if order <= 8.0 {
        0.5 + (order - 2.0) / 24.0
    } else {
        0.75 + (order - 8.0) / 32.0
    }
}

pub fn linear_phase_quality_to_fft_order(i: i32) -> i32 {
    [11, 12, 13, 14][i.clamp(0, 3) as usize]
}

/// readAllBandParameters: the band state as the audio and the graph use it, from plain values.
pub fn read_bands(v: &[f32], dest: &mut [BandState; NUM_BANDS]) {
    let scale = v[g::GAIN_SCALE] / 100.0;
    let global_la = v[g::LOOKAHEAD_ON] > 0.5;
    let global_la_ms = v[g::LOOKAHEAD_MS];
    for (i, b) in dest.iter_mut().enumerate() {
        let p = |k: usize| v[bp(i, k)];
        b.active = p(bk::ACTIVE) > 0.5;
        b.solo = p(bk::SOLO) > 0.5;
        b.dynamic = p(bk::DYN_ON) > 0.5;
        b.ty = FilterType::from_index(p(bk::TYPE) as i32);
        b.stereo_mode = StereoMode::from_index((p(bk::STEREO) as i32).clamp(0, 5));
        b.pan = (p(bk::PAN) / 100.0).clamp(-1.0, 1.0);
        b.split_on = p(bk::SPLIT_ON) > 0.5;
        b.split_trans_db = p(bk::SPLIT_TRANS);
        b.split_tail_db = p(bk::SPLIT_TAIL);
        b.phase = p(bk::PHASE).clamp(-1.0, 1.0);
        b.frequency = p(bk::FREQ);
        b.gain_db = p(bk::GAIN) * scale;
        b.q = p(bk::Q);
        b.slope_db = if rm::is_brickwall(b.ty) {
            rm::BRICKWALL_SLOPE_DB
        } else if rm::uses_continuous_slope(b.ty) {
            rm::encode_slope_norm(p(bk::SLOPE_N))
        } else {
            slope_index_to_db(p(bk::SLOPE) as i32)
        };
        b.dyn_threshold_db = p(bk::DYN_THRESH);
        b.dyn_range_db = p(bk::DYN_RANGE);
        b.dyn_attack_ms = p(bk::DYN_ATK);
        b.dyn_release_ms = p(bk::DYN_REL);
        b.shown = p(bk::SHOWN) > 0.5;
        b.dyn_action = (p(bk::DYN_ACT) as i32).clamp(0, 1);
        b.dyn_knee_db = p(bk::DYN_KNEE);
        b.dyn_source = (p(bk::DYN_SRC) as i32).clamp(0, 5);
        b.dyn_relative = p(bk::DYN_BLEND);
        b.dyn_lookahead_ms = if global_la { global_la_ms } else { p(bk::DYN_AHEAD) };
        b.dyn_transient = p(bk::DYN_TRANS);
        b.dyn_auto = p(bk::DYN_AUTO) > 0.5;
        b.dyn_det_link = p(bk::DYN_DET_LINK) > 0.5;
        b.dyn_det_freq = p(bk::DYN_DET_FREQ);
        b.dyn_det_q = p(bk::DYN_DET_Q);
        b.dyn_below_on = p(bk::DYN_BELOW_ON) > 0.5;
        b.dyn_below_range_db = p(bk::DYN_BELOW_RANGE);
        b.dyn_below_ratio = p(bk::DYN_BELOW_RATIO) / 100.0;
        b.dyn_above_on = p(bk::DYN_ABOVE_ON) > 0.5;
        b.dyn_above_range_db = p(bk::DYN_ABOVE_RANGE);
        b.dyn_above_ratio = p(bk::DYN_ABOVE_RATIO) / 100.0;
        b.dyn_rel_free = p(bk::DYN_REL_FREE) > 0.5;
        b.dyn_rel_freq = p(bk::DYN_REL_FREQ);
        b.dyn_rel_q = p(bk::DYN_REL_Q);
        b.dyn_rel_source = (p(bk::DYN_REL_SRC) as i32).clamp(0, 5);
        b.harmonics = std::array::from_fn(|k| v[hp(i, k)] / 100.0);
    }
}

fn output_harmonics(v: &[f32]) -> [f32; 4] {
    std::array::from_fn(|k| v[hp_out(k)] / 100.0)
}

/// The range a band's harmonics come from.
fn harmonic_range(ty: FilterType) -> Range {
    use FilterType as F;
    match rm::shape_of(ty) {
        F::LowShelf | F::GLowShelf | F::HighCut | F::BrickwallHighCut => Range::Below,
        F::HighShelf | F::GHighShelf | F::LowCut | F::BrickwallLowCut => Range::Above,
        F::TiltShelf | F::FlatTilt => Range::Whole,
        _ => Range::Around,
    }
}

pub fn is_audible(b: &BandState, any_solo: bool) -> bool {
    b.active && (!any_solo || b.solo)
}

pub fn any_solo(bands: &[BandState; NUM_BANDS]) -> bool {
    bands.iter().any(|b| b.active && b.solo)
}

fn effective_split_db(b: &BandState, db: f32) -> f32 {
    if b.split_on && b.active {
        db
    } else {
        0.0
    }
}

fn side_db_to_linear(db: f32) -> f32 {
    if db <= -99.9 {
        0.0
    } else {
        rm::db_to_gain(db) as f32
    }
}

fn pan_to_position(pan: f32) -> f32 {
    (pan / 100.0).clamp(-1.0, 1.0)
}

fn zero_non_finite(s: &mut [f32]) -> bool {
    let mut found = false;
    for v in s.iter_mut() {
        let fin = v.is_finite();
        found |= !fin;
        // A select, not a branch: the loop vectorizes.
        *v = if fin { *v } else { 0.0 };
    }
    found
}

/// The output meters over one block of `l` and `r` (each in sample order, both in one pass): the
/// peak hold `state = max(|s|, state * release)` per sample, the block peak and the sum of squares.
fn output_meter_pass(l: &[f32], r: &[f32], state: [f32; 2], release: f32) -> ([f32; 2], [f32; 2], [f64; 2]) {
    meter_pass::<false>(l, r, (l, r), state, release).0
}

/// `output_meter_pass`, and with `INPUT` the input meters of `input` (as long as `l`) as
/// `update_input_meters` takes them, each block peak and in-order sum of squares, in the same
/// loop: their chains of additions then run beside the output's instead of after them.
#[allow(clippy::type_complexity)]
fn meter_pass<const INPUT: bool>(l: &[f32], r: &[f32], input: (&[f32], &[f32]), mut state: [f32; 2], release: f32) -> (([f32; 2], [f32; 2], [f64; 2]), ([f32; 2], [f64; 2])) {
    debug_assert!(input.0.len() == l.len() && input.1.len() == l.len());
    let (mut block_peak, mut sum) = ([0.0f32; 2], [0.0f64; 2]);
    let (mut in_peak, mut in_sum) = ([0.0f32; 2], [0.0f64; 2]);
    let mut meter_input = |a: f32, b: f32| {
        if INPUT {
            in_peak = [in_peak[0].max(a.abs()), in_peak[1].max(b.abs())];
            in_sum[0] += a as f64 * a as f64;
            in_sum[1] += b as f64 * b as f64;
        }
    };
    // Rounding is monotone, so the multiply distributes over max: eight samples fold into
    // max(their own hold from zero, state multiplied by release eight times), which takes the max
    // out of the state's dependency chain and leaves every rounding as it was.
    let ((lc, lt), (rc, rt)) = (l.as_chunks::<8>(), r.as_chunks::<8>());
    let ((xc, xt), (yc, yt)) = (input.0.as_chunks::<8>(), input.1.as_chunks::<8>());
    for (((a, b), x), y) in lc.iter().zip(rc).zip(xc).zip(yc) {
        let mut hold = [0.0f32; 2];
        for k in 0..8 {
            let m = [a[k].abs(), b[k].abs()];
            block_peak = [block_peak[0].max(m[0]), block_peak[1].max(m[1])];
            hold = [m[0].max(hold[0] * release), m[1].max(hold[1] * release)];
            sum[0] += a[k] as f64 * a[k] as f64;
            sum[1] += b[k] as f64 * b[k] as f64;
            meter_input(x[k], y[k]);
        }
        for c in 0..2 {
            let mut decayed = state[c];
            for _ in 0..8 {
                decayed *= release;
            }
            state[c] = hold[c].max(decayed);
        }
    }
    for (((&a, &b), &x), &y) in lt.iter().zip(rt).zip(xt).zip(yt) {
        let m = [a.abs(), b.abs()];
        block_peak = [block_peak[0].max(m[0]), block_peak[1].max(m[1])];
        state = [m[0].max(state[0] * release), m[1].max(state[1] * release)];
        sum[0] += a as f64 * a as f64;
        sum[1] += b as f64 * b as f64;
        meter_input(x, y);
    }
    ((state, block_peak, sum), (in_peak, in_sum))
}

/// `db_to_gain` of the last level asked for: a settled gain costs no `pow` per block.
#[derive(Clone, Copy)]
struct GainCache {
    db_bits: u32,
    gain: f32,
}

impl Default for GainCache {
    fn default() -> Self {
        Self { db_bits: 0.0f32.to_bits(), gain: rm::db_to_gain(0.0) as f32 }
    }
}

impl GainCache {
    fn gain(&mut self, db: f32) -> f32 {
        if db.to_bits() != self.db_bits {
            *self = Self { db_bits: db.to_bits(), gain: rm::db_to_gain(db) as f32 };
        }
        self.gain
    }
}

/// The audible bands' (type, frequency, gain, q, slope) bits in order, their count, the rate's bits.
type AutoGainKey = ([(FilterType, u32, u32, u32, i32); NUM_BANDS], usize, u64);

#[derive(Clone, Copy, Default)]
struct BandSmoother {
    log_frequency: Smoothed,
    gain_db: Smoothed,
    log_q: Smoothed,
    wet_mix: Smoothed,
    split_trans_db: Smoothed,
    split_tail_db: Smoothed,
}

#[derive(Clone, Copy)]
struct SliceMix {
    start: f32,
    end: f32,
}

impl Default for SliceMix {
    fn default() -> Self {
        Self { start: 1.0, end: 1.0 }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct LatencyConfig {
    mode: i32,
    lp_order: i32,
    lookahead: usize,
    drive: bool,
    spectral: bool,
    split: bool,
    band_harmonics: bool,
    output_harmonics: bool,
}

impl LatencyConfig {
    fn same_latency_as(&self, o: &LatencyConfig) -> bool {
        (self.mode != 0) == (o.mode != 0)
            && (self.mode == 4) == (o.mode == 4)
            && (self.mode == 0 || self.lp_order == o.lp_order)
            && self.lookahead == o.lookahead
            && self.drive == o.drive
            && self.spectral == o.spectral
            && self.split == o.split
            && self.band_harmonics == o.band_harmonics
            && self.output_harmonics == o.output_harmonics
    }
}

/// A buffer of two channels, `MAX_CHUNK` (or more) frames each.
#[derive(Default)]
struct Stereo {
    l: Vec<f32>,
    r: Vec<f32>,
}

impl Stereo {
    fn new(n: usize) -> Self {
        Self { l: vec![0.0; n], r: vec![0.0; n] }
    }
    fn ch(&mut self, c: usize) -> &mut Vec<f32> {
        if c == 0 {
            &mut self.l
        } else {
            &mut self.r
        }
    }
}

pub struct Engine {
    pub shared: Arc<Shared>,
    pub notifier: Option<openplugin::core::HostNotifier>,
    prepared: bool,
    pub base_sample_rate: f64,
    pub current_sample_rate: f64,
    pub oversampling: bool,
    io_channels: usize,

    smoothers: [BandSmoother; NUM_BANDS],
    input_gain_db: Smoothed,
    output_gain_db: Smoothed,
    width_percent: Smoothed,
    side_linear: Smoothed,
    pan_position: Smoothed,
    bypass_wet: Smoothed,

    bands: Vec<EqBand>,
    split_tail_bands: Vec<EqBand>,
    dynamics: Vec<DynamicsEngine>,
    band_was_dry: [bool; NUM_BANDS],
    tail_was_dry: [bool; NUM_BANDS],
    split_flags: [bool; NUM_BANDS],
    any_split_bands: bool,
    any_band_harmonics: bool,
    /// Seconds the filters of the bands' harmonics ring.
    band_harmonics_ring: f64,
    split_engaged: bool,
    split_delay_samples: usize,
    latched: LatencyConfig,
    latency_primed: bool,
    latency_switch_pending: bool,
    latency_fade_gain: f32,
    latency_mute_remaining: i64,
    kernel_wait_samples: i64,
    held_drive: f32,
    held_spectral_amount: f32,
    split_separator: SplitSeparator,

    dry_input: Stereo,
    /// A one-chunk block's input as its meters read it, metered with the output (see `process`).
    input_copy: Stereo,
    detector_scratch: Stereo,
    audition_capture: Stereo,
    split_trans: Stereo,
    split_tonal: Stereo,
    mono_scratch: Vec<f32>,

    linear_phase: LinearPhaseEngine,
    saturator: Saturator,
    band_harmonics: Harmonics,
    output_harmonics: Harmonics,
    spectral: ResonanceEngine,
    auto_gain_designs: Vec<DesignedBand>,
    /// Auto gain's compensation, with the audible bands' design inputs and the rate it is from.
    auto_gain: Option<(AutoGainKey, f32)>,
    audition_band: Box<EqBand>,
    detector_monitor: Box<EqBand>,
    reported_latency: usize,
    pub reported_latency_base: usize,

    oversampler_up: [Option<Halfband>; 2],
    oversampler_down: [Option<Halfband>; 2],
    sidechain_up: [Option<Halfband>; 2],
    oversampler_latency: usize,
    over_main: Stereo,
    over_side: Stereo,

    last_window_shape: i32,
    last_window_parameter: f32,
    last_impulse_padding: i32,
    pub non_realtime: bool,
    lookahead_samples: usize,

    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
    side_delay_l: Vec<f32>,
    side_delay_r: Vec<f32>,
    delay_write: usize,

    last_curve_request: Option<CurveRequest>,
    curve_submit_pending: bool,
    was_fully_bypassed: bool,
    graph_scratch: Box<GraphSnapshot>,
    /// Something the graph shows changed since `graph_scratch` was built.
    graph_dirty: bool,
    /// Bands whose design (or tail band's) changed since; their entries are rebuilt alone.
    graph_band_dirty: [bool; NUM_BANDS],
    /// `graph_generation` right after this engine's last publish.
    graph_seen: u64,
    /// The band state read from the values of serial `params_serial` (taken out while a block runs),
    /// and what derives from it alone: `solo`, `any_dynamic`.
    params: Option<Box<[BandState; NUM_BANDS]>>,
    values_serial: u64,
    params_serial: Option<u64>,
    /// This block read new values.
    fresh: bool,
    solo: bool,
    any_dynamic: bool,
    /// The bands hold `apply_band_targets(params, None, true)` for the current `params`.
    targets_applied: bool,
    /// No band smoother moved since the last segment found them all settled.
    bands_settled: bool,
    input_gain: GainCache,
    output_gain: GainCache,
    /// The output peak meter's per-sample decay at the current rate.
    meter_release: f32,
}

impl Engine {
    pub fn new(shared: Arc<Shared>, spectral: ResonanceEngine) -> Self {
        Self {
            shared,
            notifier: None,
            prepared: false,
            base_sample_rate: 44100.0,
            current_sample_rate: 44100.0,
            oversampling: false,
            io_channels: 2,
            smoothers: [BandSmoother::default(); NUM_BANDS],
            input_gain_db: Smoothed::default(),
            output_gain_db: Smoothed::default(),
            width_percent: Smoothed::default(),
            side_linear: Smoothed::default(),
            pan_position: Smoothed::default(),
            bypass_wet: Smoothed::default(),
            bands: (0..NUM_BANDS).map(|_| EqBand::default()).collect(),
            split_tail_bands: (0..NUM_BANDS).map(|_| EqBand::default()).collect(),
            dynamics: (0..NUM_BANDS).map(|_| DynamicsEngine::default()).collect(),
            band_was_dry: [false; NUM_BANDS],
            tail_was_dry: [true; NUM_BANDS],
            split_flags: [false; NUM_BANDS],
            any_split_bands: false,
            any_band_harmonics: false,
            band_harmonics_ring: 0.0,
            split_engaged: false,
            split_delay_samples: 0,
            latched: LatencyConfig::default(),
            latency_primed: false,
            latency_switch_pending: false,
            latency_fade_gain: 1.0,
            latency_mute_remaining: 0,
            kernel_wait_samples: 0,
            held_drive: 0.0,
            held_spectral_amount: 0.0,
            split_separator: SplitSeparator::default(),
            dry_input: Stereo::default(),
            input_copy: Stereo::default(),
            detector_scratch: Stereo::default(),
            audition_capture: Stereo::default(),
            split_trans: Stereo::default(),
            split_tonal: Stereo::default(),
            mono_scratch: Vec::new(),
            linear_phase: LinearPhaseEngine::new(),
            saturator: Saturator::default(),
            band_harmonics: Harmonics::default(),
            output_harmonics: Harmonics::default(),
            spectral,
            auto_gain_designs: vec![DesignedBand::default(); NUM_BANDS],
            auto_gain: None,
            audition_band: Box::default(),
            detector_monitor: Box::default(),
            reported_latency: 0,
            reported_latency_base: 0,
            oversampler_up: [None, None],
            oversampler_down: [None, None],
            sidechain_up: [None, None],
            oversampler_latency: 0,
            over_main: Stereo::default(),
            over_side: Stereo::default(),
            last_window_shape: -1,
            last_window_parameter: -1.0,
            last_impulse_padding: -1,
            non_realtime: false,
            lookahead_samples: 0,
            delay_l: Vec::new(),
            delay_r: Vec::new(),
            side_delay_l: Vec::new(),
            side_delay_r: Vec::new(),
            delay_write: 0,
            last_curve_request: None,
            curve_submit_pending: true,
            was_fully_bypassed: false,
            graph_scratch: Box::default(),
            graph_dirty: true,
            graph_band_dirty: [false; NUM_BANDS],
            graph_seen: 0,
            params: Some(Box::new([BandState::default(); NUM_BANDS])),
            values_serial: 0,
            params_serial: None,
            fresh: true,
            solo: false,
            any_dynamic: false,
            targets_applied: false,
            bands_settled: false,
            input_gain: GainCache::default(),
            output_gain: GainCache::default(),
            meter_release: 0.0,
        }
    }

    /// Main thread. Allocates. `oversample` is the 2x state to run at.
    pub fn prepare(&mut self, host_rate: f64, values: &[f32], oversample: bool) {
        self.base_sample_rate = host_rate;
        self.oversampling = oversample;
        let sr = host_rate * if oversample { 2.0 } else { 1.0 };
        self.current_sample_rate = sr;
        self.meter_release = 0.1f64.powf(1.0 / (0.35 * sr.max(1.0))) as f32;
        self.prepared = false;
        let n = MAX_CHUNK * 2;
        self.mono_scratch = vec![0.0; n];
        for s in [&mut self.dry_input, &mut self.input_copy, &mut self.detector_scratch, &mut self.audition_capture, &mut self.split_trans, &mut self.split_tonal] {
            *s = Stereo::new(n);
        }
        self.over_main = Stereo::new(2 * MAX_CHUNK);
        self.over_side = Stereo::new(2 * MAX_CHUNK);
        let design = || Halfband::design(host_rate.max(1.0), 0.45 * host_rate.max(1.0), 80.0);
        self.oversampler_up = [design(), design()];
        self.oversampler_down = [design(), design()];
        self.sidechain_up = [design(), design()];
        self.oversampler_latency = self.oversampler_up[0].as_ref().map(|f| (2.0 * f.group_delay_base_samples(1000.0, host_rate.max(1.0))).ceil() as usize).unwrap_or(0);

        for b in self.bands.iter_mut().chain(self.split_tail_bands.iter_mut()) {
            b.prepare(sr);
        }
        for d in self.dynamics.iter_mut() {
            d.prepare(sr, MAX_CHUNK);
        }
        let mut params = [BandState::default(); NUM_BANDS];
        read_bands(values, &mut params);
        let solo = any_solo(&params);
        self.snap_smoothers(&params, solo, values);
        self.apply_band_targets(&params, None, true);
        self.linear_phase.prepare(sr);
        self.saturator.prepare(sr, 2 * MAX_CHUNK);
        self.band_harmonics.prepare(sr, NUM_BANDS, true);
        self.output_harmonics.prepare(sr, 1, false);
        self.spectral.prepare(sr);
        self.split_separator.prepare(sr);
        self.reset_split_engine();
        // The first block latches this; the host reads latency and tail before it.
        let wanted = self.read_latency_config(&params, solo, values);
        self.reported_latency_base = self.host_latency(&wanted);
        self.latched = LatencyConfig {
            mode: values[g::PROCESSING_MODE] as i32,
            lp_order: linear_phase_quality_to_fft_order(self.effective_lp_quality(values)),
            band_harmonics: wanted.band_harmonics,
            output_harmonics: wanted.output_harmonics,
            ..Default::default()
        };
        self.latency_primed = false;
        self.kernel_wait_samples = 0;
        self.latency_switch_pending = false;
        self.latency_fade_gain = 1.0;
        self.latency_mute_remaining = 0;
        self.audition_band.prepare(sr);
        self.detector_monitor.prepare(sr);
        if self.delay_l.len() < DELAY_CAPACITY {
            self.delay_l = vec![0.0; DELAY_CAPACITY];
            self.delay_r = vec![0.0; DELAY_CAPACITY];
            self.side_delay_l = vec![0.0; DELAY_CAPACITY];
            self.side_delay_r = vec![0.0; DELAY_CAPACITY];
            self.delay_write = 0;
        }
        self.last_curve_request = None;
        self.curve_submit_pending = true;
        self.submit_linear_phase_request(&params, solo, values);
        self.params_serial = None;
        self.graph_dirty = true;
        self.publish_applied_graph(&params, solo);
        self.shared.base_sample_rate.store(host_rate as f32);
        self.shared.oversampling.store(oversample, Ordering::Relaxed);
        self.prepared = true;
    }

    pub fn reset(&mut self) {
        self.latency_primed = false; // the next block latches again, so split engages as it does after prepare
        for b in self.bands.iter_mut().chain(self.split_tail_bands.iter_mut()) {
            b.reset_state();
        }
        self.audition_band.reset_state();
        self.detector_monitor.reset_state();
        self.linear_phase.reset();
        self.spectral.reset();
        self.band_harmonics.reset();
        self.output_harmonics.reset();
        self.reset_split_engine();
        for f in [&mut self.oversampler_up, &mut self.oversampler_down, &mut self.sidechain_up] {
            for x in f.iter_mut().flatten() {
                x.reset();
            }
        }
        self.delay_l.fill(0.0);
        self.delay_r.fill(0.0);
        self.side_delay_l.fill(0.0);
        self.side_delay_r.fill(0.0);
        for d in self.dynamics.iter_mut() {
            d.reset();
        }
    }

    /// After a state load (no audio running): take the new latency configuration at once, so
    /// `latency()` is already true before the next block.
    pub fn relatch(&mut self, values: &[f32]) {
        if !self.prepared {
            return;
        }
        let mut params = [BandState::default(); NUM_BANDS];
        read_bands(values, &mut params);
        let solo = any_solo(&params);
        self.update_band_flags(&params);
        let wanted = self.read_latency_config(&params, solo, values);
        self.latch_latency_config(wanted);
        // Not primed: the next block latches the configuration again, so a reset in between (the LV2
        // shell resets after a restore's second load) cannot leave split off with the latency on.
        self.latency_switch_pending = false;
        if self.latched.mode != 0 {
            self.linear_phase.set_expected_order(self.latched.lp_order);
            self.last_curve_request = None;
            self.submit_linear_phase_request(&params, solo, values);
        }
        let mut latency = self.latched.lookahead + if self.split_engaged { self.split_separator.latency_samples() } else { 0 };
        if self.latched.mode != 0 {
            latency += self.linear_phase.latency_samples();
        }
        latency += self.stage_latency(&self.latched);
        self.reported_latency = latency;
        self.latency_mute_remaining = latency as i64;
        self.reported_latency_base = if self.oversampling { self.oversampler_latency + latency.div_ceil(2) } else { latency };
        self.shared.reported_latency.store(self.reported_latency_base as i32, Ordering::Relaxed);
        if let Some(n) = &self.notifier {
            n.latency_changed();
        }
    }

    pub fn effective_lp_quality(&self, v: &[f32]) -> i32 {
        if self.non_realtime {
            let rc = v[g::RENDER_QUALITY] as i32;
            if (1..=4).contains(&rc) {
                return (rc - 1).clamp(0, 3);
            }
        }
        v[g::LINEAR_PHASE_QUALITY] as i32
    }

    /// The 2x state the audio should run at, given the realtime switch and the render choice.
    pub fn wanted_oversampling(&self, v: &[f32]) -> bool {
        let rc = v[g::RENDER_OVERSAMPLE] as i32;
        let rt = v[g::OVERSAMPLE2X] > 0.5;
        if self.non_realtime {
            if rc == 0 {
                rt
            } else {
                rc == 2
            }
        } else {
            rt
        }
    }

    fn snap_smoothers(&mut self, params: &[BandState; NUM_BANDS], solo: bool, v: &[f32]) {
        let sr = self.current_sample_rate;
        for i in 0..NUM_BANDS {
            let b = &params[i];
            let s = &mut self.smoothers[i];
            s.log_frequency.reset(sr, FREQUENCY_RAMP);
            s.gain_db.reset(sr, GAIN_RAMP);
            s.log_q.reset(sr, Q_RAMP);
            s.wet_mix.reset(sr, BAND_BYPASS_RAMP);
            s.split_trans_db.reset(sr, GAIN_RAMP);
            s.split_tail_db.reset(sr, GAIN_RAMP);
            s.log_frequency.set_current_and_target(rm::clamp_frequency(b.frequency, sr).ln());
            s.gain_db.set_current_and_target(b.gain_db);
            s.log_q.set_current_and_target(rm::clamp_q(b.q).ln());
            s.wet_mix.set_current_and_target(if is_audible(b, solo) { 1.0 } else { 0.0 });
            s.split_trans_db.set_current_and_target(effective_split_db(b, b.split_trans_db));
            s.split_tail_db.set_current_and_target(effective_split_db(b, b.split_tail_db));
            self.band_was_dry[i] = s.wet_mix.current() <= 1.0e-6;
        }
        self.input_gain_db.reset(sr, 0.02);
        self.input_gain_db.set_current_and_target(v[g::INPUT_GAIN]);
        self.output_gain_db.reset(sr, OUTPUT_RAMP);
        self.width_percent.reset(sr, WIDTH_RAMP);
        self.side_linear.reset(sr, WIDTH_RAMP);
        self.pan_position.reset(sr, WIDTH_RAMP);
        self.bypass_wet.reset(sr, GLOBAL_BYPASS_RAMP);
        self.output_gain_db.set_current_and_target(v[g::OUTPUT_GAIN]);
        self.width_percent.set_current_and_target(v[g::STEREO_WIDTH]);
        self.side_linear.set_current_and_target(side_db_to_linear(v[g::SIDE_GAIN]));
        self.pan_position.set_current_and_target(pan_to_position(v[g::OUTPUT_PAN]));
        let bypassed = v[g::BYPASS] > 0.5;
        self.bypass_wet.set_current_and_target(if bypassed { 0.0 } else { 1.0 });
        self.was_fully_bypassed = bypassed;
    }

    fn set_smoother_targets(&mut self, params: &[BandState; NUM_BANDS], solo: bool, v: &[f32]) {
        let sr = self.current_sample_rate;
        for i in 0..NUM_BANDS {
            let b = &params[i];
            let s = &mut self.smoothers[i];
            s.log_frequency.set_target(rm::clamp_frequency(b.frequency, sr).ln());
            s.gain_db.set_target(b.gain_db);
            s.log_q.set_target(rm::clamp_q(b.q).ln());
            s.wet_mix.set_target(if is_audible(b, solo) { 1.0 } else { 0.0 });
            s.split_trans_db.set_target(effective_split_db(b, b.split_trans_db));
            s.split_tail_db.set_target(effective_split_db(b, b.split_tail_db));
        }
        self.input_gain_db.set_target(v[g::INPUT_GAIN]);
        self.output_gain_db.set_target(v[g::OUTPUT_GAIN]);
        self.width_percent.set_target(v[g::STEREO_WIDTH]);
        self.side_linear.set_target(side_db_to_linear(v[g::SIDE_GAIN]));
        self.pan_position.set_target(pan_to_position(v[g::OUTPUT_PAN]));
        self.bypass_wet.set_target(if v[g::BYPASS] > 0.5 { 0.0 } else { 1.0 });
    }

    fn update_band_flags(&mut self, params: &[BandState; NUM_BANDS]) {
        let mut any = false;
        for i in 0..NUM_BANDS {
            self.split_flags[i] = params[i].split_on && params[i].active;
            any |= self.split_flags[i];
        }
        self.any_split_bands = any;
        // Not the audible ones: a solo must not change the latency.
        let sounding = || params.iter().filter(|b| b.active && harmonics::any(&b.harmonics));
        self.any_band_harmonics = sounding().next().is_some();
        let ring = |b: &BandState| harmonic_range(b.ty).tail(b.frequency, rm::effective_q(b.ty, b.q));
        self.band_harmonics_ring = sounding().map(ring).fold(0.0, f64::max);
    }

    #[allow(clippy::too_many_arguments)]
    fn design_band_pair(&mut self, i: usize, b: &BandState, frequency: f32, gain_db: f32, q: f32, trans_db: f32, tail_db: f32) -> bool {
        let changed = self.bands[i].apply_if_changed(b.ty, frequency, gain_db + trans_db, q, b.slope_db);
        if self.any_split_bands || self.split_engaged {
            let (main, tail) = (&self.bands[i], &mut self.split_tail_bands[i]);
            tail.set_pan(b.pan);
            if tail.stereo_mode() != b.stereo_mode {
                tail.set_stereo_mode(b.stereo_mode);
                tail.reset_state();
            }
            self.graph_band_dirty[i] |= tail.apply_like(main, b.ty, frequency, gain_db + tail_db, q, b.slope_db);
        }
        self.graph_band_dirty[i] |= changed;
        changed
    }

    fn apply_band_targets(&mut self, params: &[BandState; NUM_BANDS], offset: Option<&[f32; NUM_BANDS]>, use_targets: bool) {
        self.update_band_flags(params);
        let sr = self.current_sample_rate;
        for i in 0..NUM_BANDS {
            let b = params[i];
            let s = self.smoothers[i];
            let frequency = if use_targets || !s.log_frequency.is_smoothing() { rm::clamp_frequency(b.frequency, sr) } else { s.log_frequency.current().exp() };
            let q = if use_targets || !s.log_q.is_smoothing() { rm::clamp_q(b.q) } else { s.log_q.current().exp() };
            let gain = (if use_targets { b.gain_db } else { s.gain_db.current() }) + offset.map(|o| o[i]).unwrap_or(0.0);
            let trans = if use_targets { effective_split_db(&b, b.split_trans_db) } else { s.split_trans_db.current() };
            let tail = if use_targets { effective_split_db(&b, b.split_tail_db) } else { s.split_tail_db.current() };
            self.bands[i].set_pan(b.pan);
            if self.bands[i].stereo_mode() != b.stereo_mode {
                self.bands[i].set_stereo_mode(b.stereo_mode);
                self.bands[i].reset_state();
            }
            if self.design_band_pair(i, &b, frequency, gain, q, trans, tail) {
                self.shared.design_updates.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn reset_split_engine(&mut self) {
        self.split_separator.reset();
        for b in self.split_tail_bands.iter_mut() {
            b.reset_state();
        }
        self.tail_was_dry = [true; NUM_BANDS];
        self.split_engaged = false;
        // Whether the tail bands get designed follows split_engaged.
        self.targets_applied = false;
        self.split_delay_samples = 0;
        self.shared.split_transient_meter.store(0.0);
        self.shared.split_tonal_meter.store(0.0);
        self.shared.split_ratio_meter.store(0.5);
    }

    fn active_lookahead_samples(&self, params: &[BandState; NUM_BANDS], solo: bool, v: &[f32]) -> usize {
        let twenty = (0.020 * self.current_sample_rate).round() as usize;
        if v[g::LOOKAHEAD_ON] > 0.5 {
            return twenty;
        }
        if params.iter().any(|b| b.dynamic && b.dyn_lookahead_ms > 0.05 && rm::supports_dynamics(b.ty) && is_audible(b, solo)) {
            return twenty;
        }
        0
    }

    fn read_latency_config(&self, params: &[BandState; NUM_BANDS], solo: bool, v: &[f32]) -> LatencyConfig {
        let mode = v[g::PROCESSING_MODE] as i32;
        LatencyConfig {
            mode,
            lp_order: linear_phase_quality_to_fft_order(self.effective_lp_quality(v)),
            lookahead: self.active_lookahead_samples(params, solo, v),
            drive: v[g::DRIVE] > 1.0e-4,
            spectral: v[g::SPECTRAL_AMOUNT] > 1.0e-4,
            split: (self.any_split_bands || self.shared.other_slot_split.load(Ordering::Relaxed)) && mode == 0,
            band_harmonics: self.any_band_harmonics,
            output_harmonics: harmonics::any(&output_harmonics(v)),
        }
    }

    /// The latency `c` gives once latched; the same sum as `process` makes from the latched state.
    fn latency_of(&self, c: &LatencyConfig) -> usize {
        let mut latency = c.lookahead + if c.split { self.split_separator.latency_samples() } else { 0 };
        if c.mode != 0 && c.mode != 4 {
            latency += kernel_length_for_order(c.lp_order) / 2;
        }
        latency + self.stage_latency(c)
    }

    /// `latency_of` at the host's rate.
    fn host_latency(&self, c: &LatencyConfig) -> usize {
        let latency = self.latency_of(c);
        if self.oversampling { self.oversampler_latency + latency.div_ceil(2) } else { latency }
    }

    /// The delay of the stages after the band chain that `c` turns on.
    fn stage_latency(&self, c: &LatencyConfig) -> usize {
        let mut latency = if c.drive { self.saturator.latency_samples() } else { 0 };
        if c.spectral {
            latency += self.spectral.latency_samples();
        }
        latency + (usize::from(c.band_harmonics) + usize::from(c.output_harmonics)) * Harmonics::LATENCY
    }

    /// Samples the output may still ring after its input and the latency.
    pub fn tail_samples(&self) -> usize {
        let mut seconds = 0.0;
        if self.latched.band_harmonics {
            seconds += self.band_harmonics_ring + Harmonics::dc_tail();
        }
        if self.latched.output_harmonics {
            seconds += Harmonics::dc_tail();
        }
        let tail = (seconds * self.current_sample_rate).ceil() as usize;
        if self.oversampling { tail.div_ceil(2) } else { tail }
    }

    fn latch_latency_config(&mut self, c: LatencyConfig) {
        if c.split != self.split_engaged {
            self.reset_split_engine();
            self.split_engaged = c.split;
        }
        if c.spectral && !self.latched.spectral {
            self.spectral.reset();
        }
        if c.band_harmonics && !self.latched.band_harmonics {
            self.band_harmonics.reset();
        }
        if c.output_harmonics && !self.latched.output_harmonics {
            self.output_harmonics.reset();
        }
        self.latched = c;
    }

    fn apply_latency_transition(&mut self, io: &mut [&mut [f32]], n: usize) {
        if !self.latency_switch_pending && self.latency_mute_remaining <= 0 && self.latency_fade_gain >= 1.0 {
            return;
        }
        let step = 1.0 / ((LATENCY_FADE_SECONDS * self.current_sample_rate).round() as i64).max(1) as f32;
        for i in 0..n {
            if self.latency_switch_pending {
                self.latency_fade_gain = (self.latency_fade_gain - step).max(0.0);
            } else if self.latency_mute_remaining > 0 {
                self.latency_mute_remaining -= 1;
            } else {
                self.latency_fade_gain = (self.latency_fade_gain + step).min(1.0);
            }
            for ch in io.iter_mut().take(2) {
                ch[i] *= self.latency_fade_gain;
            }
        }
    }

    fn push_delay(&mut self, l: f32, r: f32) {
        if self.delay_l.is_empty() {
            return;
        }
        self.delay_l[self.delay_write] = l;
        self.delay_r[self.delay_write] = r;
        // The wrap of `% len` without a division per sample: the write index stays below len.
        self.delay_write = if self.delay_write + 1 == self.delay_l.len() { 0 } else { self.delay_write + 1 };
    }

    /// `write` is `delay_write`, below `line.len()`, so the index before the wrap is at least -len.
    fn read_line(line: &[f32], write: usize, delay: usize) -> f32 {
        if line.is_empty() {
            return 0.0;
        }
        let len = line.len() as i64;
        let age = (delay as i64).clamp(0, len - 1);
        let mut idx = write as i64 - 1 - age;
        if idx < 0 {
            idx += len;
        }
        line[idx as usize]
    }

    fn read_delay(&self, ch: usize, d: usize) -> f32 {
        Self::read_line(if ch == 0 { &self.delay_l } else { &self.delay_r }, self.delay_write, d)
    }

    fn write_side_delay_slot(&mut self, l: f32, r: f32) {
        if self.side_delay_l.is_empty() {
            return;
        }
        let slot = if self.delay_write == 0 { self.side_delay_l.len() - 1 } else { self.delay_write - 1 };
        self.side_delay_l[slot] = l;
        self.side_delay_r[slot] = r;
    }

    /// processBlock: the host block, main channels in `io` (1 or 2), sidechain optional.
    /// `values_serial` changes whenever `values` did.
    pub fn process(&mut self, values: &[f32], values_serial: u64, io: &mut [&mut [f32]], sidechain: Option<&[&[f32]]>, frames: usize) {
        if !self.prepared || frames == 0 || io.is_empty() {
            return;
        }
        self.values_serial = values_serial;
        let frames = io.iter().map(|c| c.len()).fold(frames, usize::min);
        self.io_channels = io.len().min(2);
        let chans = self.io_channels;
        for ch in io.iter_mut().take(chans) {
            zero_non_finite(&mut ch[..frames]);
        }
        // A block of one chunk meters its input in the output meters' pass, so the two chains of
        // additions overlap: the input is kept as the meters read it, before anything changes it.
        // Not for an empty block (a channel shorter than `frames`), whose input meters stay as they were.
        let late_input_meters = frames > 0 && frames <= MAX_CHUNK;
        if late_input_meters {
            for (c, ch) in io.iter().enumerate().take(chans) {
                self.input_copy.ch(c)[..frames].copy_from_slice(&ch[..frames]);
            }
        }
        let mut offset = 0;
        while offset < frames {
            let count = MAX_CHUNK.min(frames - offset);
            self.process_host_chunk(values, io, sidechain, offset, count, !late_input_meters);
            offset += count;
        }
        let mut recovered = false;
        for ch in io.iter_mut().take(chans) {
            recovered |= zero_non_finite(&mut ch[..frames]);
        }
        if recovered {
            for b in self.bands.iter_mut().chain(self.split_tail_bands.iter_mut()) {
                b.reset_state();
            }
            self.audition_band.reset_state();
            self.band_harmonics.reset();
            self.output_harmonics.reset();
            self.shared.nonfinite_recoveries.fetch_add(1, Ordering::Relaxed);
        }
        self.update_meters(io, frames, late_input_meters);
        self.push_analyzer(true, io, frames);
        // Only the audio thread writes it: no read-modify-write needed.
        let ran = self.shared.last_audio_ms.load(Ordering::Relaxed);
        self.shared.last_audio_ms.store(ran.wrapping_add(1), Ordering::Relaxed);
    }

    fn process_host_chunk(&mut self, v: &[f32], io: &mut [&mut [f32]], sidechain: Option<&[&[f32]]>, off: usize, n: usize, meter_input: bool) {
        let chans = self.io_channels;
        let mut chunk: [&mut [f32]; 2] = Default::default();
        {
            let (a, b) = io.split_at_mut(1.min(io.len()));
            chunk[0] = &mut a[0][off..off + n];
            if chans > 1 {
                chunk[1] = &mut b[0][off..off + n];
            }
        }
        let main = &mut chunk[..chans];
        if meter_input {
            self.update_input_meters(main, n);
        }
        self.input_gain_db.set_target(v[g::INPUT_GAIN]);
        if self.input_gain_db.is_smoothing() {
            for i in 0..n {
                let gain = rm::db_to_gain(self.input_gain_db.next()) as f32;
                for ch in main.iter_mut() {
                    ch[i] *= gain;
                }
            }
        } else {
            let gain = self.input_gain.gain(self.input_gain_db.current());
            if (gain - 1.0).abs() > 1.0e-6 {
                for ch in main.iter_mut() {
                    for s in ch.iter_mut() {
                        *s *= gain;
                    }
                }
            }
        }
        let sc: Option<(&[f32], &[f32])> = sidechain.and_then(|s| {
            let l = s.first()?;
            let r = s.get(1).unwrap_or(l);
            (l.len() >= off + n && r.len() >= off + n).then(|| (&l[off..off + n], &r[off..off + n]))
        });
        self.push_analyzer(false, main, n);
        if let Some((l, r)) = sc {
            self.shared.side_l.push_samples(l);
            self.shared.side_r.push_samples(r);
        }

        if !self.oversampling {
            self.process_core(v, main, n, sc);
            return;
        }
        // Upsample, run the core at the internal rate, downsample back.
        let mut over = std::mem::take(&mut self.over_main);
        for c in 0..2 {
            let src: &[f32] = &main[c.min(chans - 1)][..n];
            if let Some(up) = self.oversampler_up[c].as_mut() {
                up.upsample_2x(src, &mut over.ch(c)[..2 * n]);
            }
        }
        let mut over_sc = std::mem::take(&mut self.over_side);
        let sc_over = if let Some((l, r)) = sc {
            let [su0, su1] = &mut self.sidechain_up;
            if let (Some(a), Some(b)) = (su0.as_mut(), su1.as_mut()) {
                a.upsample_2x(l, &mut over_sc.l[..2 * n]);
                b.upsample_2x(r, &mut over_sc.r[..2 * n]);
            }
            Some((&over_sc.l[..2 * n], &over_sc.r[..2 * n]))
        } else {
            None
        };
        {
            let Stereo { l, r } = &mut over;
            let mut core: [&mut [f32]; 2] = [&mut l[..2 * n], &mut r[..2 * n]];
            self.process_core(v, &mut core[..chans], 2 * n, sc_over);
        }
        for (c, ch) in main.iter_mut().enumerate() {
            if let Some(down) = self.oversampler_down[c].as_mut() {
                down.downsample_2x(&over.ch(c)[..2 * n], &mut ch[..n]);
            }
        }
        self.over_main = over;
        self.over_side = over_sc;
    }

    fn process_core(&mut self, v: &[f32], buf: &mut [&mut [f32]], n: usize, sc: Option<(&[f32], &[f32])>) {
        let Some(mut params) = self.params.take() else { return };
        // Everything in this branch is a pure function of the values, or idempotent for them.
        self.fresh = self.params_serial != Some(self.values_serial);
        if self.fresh {
            self.params_serial = Some(self.values_serial);
            read_bands(v, &mut params);
            self.solo = any_solo(&params);
            self.any_dynamic = params.iter().any(|b| b.dynamic && rm::supports_dynamics(b.ty) && is_audible(b, self.solo));
            self.set_smoother_targets(&params, self.solo, v);
            let ultra = v[g::ULTRA_PRECISION] > 0.5;
            for b in self.bands.iter_mut().chain(self.split_tail_bands.iter_mut()) {
                b.set_ultra_precision(ultra);
            }
            self.update_band_flags(&params);
            self.targets_applied = false;
            self.bands_settled = false;
            self.graph_dirty = true;
        }
        let solo = self.solo;
        let wanted = self.read_latency_config(&params, solo, v);
        let mut latched_now = false;
        let was_primed = self.latency_primed;
        if !self.latency_primed {
            self.latency_primed = true;
            self.latch_latency_config(wanted);
        } else if !wanted.same_latency_as(&self.latched) {
            if !self.latency_switch_pending {
                self.latency_switch_pending = true;
            } else if self.latency_fade_gain <= 0.0 {
                self.latch_latency_config(wanted);
                self.latency_switch_pending = false;
                latched_now = true;
            }
        } else {
            self.latency_switch_pending = false;
            self.latched = wanted;
        }
        let mode = self.latched.mode;
        let linear = mode != 0;
        if linear {
            self.linear_phase.set_expected_order(self.latched.lp_order);
        }
        let mut hold_silent = false;
        if latched_now && linear {
            self.linear_phase.reset();
            self.kernel_wait_samples = (0.5 * self.current_sample_rate) as i64;
        }
        if self.kernel_wait_samples > 0 {
            let expected = match mode {
                2 => Target::Analog,
                3 => Target::Mixed,
                4 => Target::AnalogZeroLatency,
                _ => Target::Linear,
            } as i32;
            self.kernel_wait_samples -= n as i64;
            if !linear || self.kernel_wait_samples <= 0 {
                self.kernel_wait_samples = 0;
            } else if self.linear_phase.published_target() == expected {
                if !latched_now {
                    self.linear_phase.reset();
                }
                self.kernel_wait_samples = 0;
                latched_now = true;
            } else {
                hold_silent = true;
            }
        }
        if self.fresh {
            let dplus = v[g::DIGITAL_PLUS] as i32;
            for b in self.bands.iter_mut().chain(self.split_tail_bands.iter_mut()) {
                b.set_digital_plus_steps(dplus);
            }
        }
        self.split_delay_samples = if self.split_engaged { self.split_separator.latency_samples() } else { 0 };
        self.shared.lp_omits_split.store(self.any_split_bands && linear, Ordering::Relaxed);
        let pad = v[g::IMPULSE_PADDING] as i32;
        if pad != self.last_impulse_padding {
            self.last_impulse_padding = pad;
            self.last_curve_request = None;
        }
        let ws = v[g::WINDOW_SHAPE] as i32;
        let wp = v[g::WINDOW_PARAMETER];
        if ws != self.last_window_shape || wp != self.last_window_parameter {
            self.last_window_shape = ws;
            self.last_window_parameter = wp;
            self.last_curve_request = None;
        }
        if self.shared.force_kernel.load(Ordering::Relaxed) && self.shared.force_kernel.swap(false, Ordering::Relaxed) {
            self.last_curve_request = None;
            self.curve_submit_pending = true;
        }
        self.submit_linear_phase_request(&params, solo, v);
        // Offline there is time: the block waits for its kernel instead of running on the previous
        // one. Not while the test hook holds the worker, where the wait could only time out.
        if self.non_realtime && linear && !self.linear_phase.designs_held() {
            let asked = Instant::now();
            while !self.linear_phase.designs_settled() && asked.elapsed() < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_millis(1)); // rt-lint: allow(RT-4) offline only
            }
        }

        self.lookahead_samples = self.latched.lookahead;
        let mut latency = self.lookahead_samples + self.split_delay_samples;
        if linear {
            latency += self.linear_phase.latency_samples();
        }
        latency += self.stage_latency(&self.latched);
        if hold_silent {
            self.latency_fade_gain = 0.0;
            self.latency_mute_remaining = self.latency_mute_remaining.max(n as i64 + 1);
        } else if latched_now {
            self.latency_mute_remaining = latency as i64;
        } else if was_primed && latency != self.reported_latency {
            self.latency_fade_gain = 0.0;
            self.latency_mute_remaining = latency as i64;
        }
        self.reported_latency = latency;
        // The host hears of a latency change in the block that asks for it, not after the 5 ms fade
        // (the JUCE build reports after the fade; the conformance kit needs the same block).
        let base = self.host_latency(&wanted);
        self.shared.reported_latency.store(base as i32, Ordering::Relaxed);
        if base != self.reported_latency_base {
            self.reported_latency_base = base;
            if let Some(n) = &self.notifier {
                n.latency_changed();
            }
        }

        let mut offset = 0;
        while offset < n {
            let count = MAX_CHUNK.min(n - offset);
            let hear_detector = self.shared.detector_audition_band.load(Ordering::Relaxed) >= 0;
            if hear_detector {
                for (c, ch) in buf.iter().enumerate().take(2) {
                    self.audition_capture.ch(c)[..count].copy_from_slice(&ch[offset..offset + count]);
                }
            }
            self.process_segment(v, buf, offset, count, &params, solo, linear, sc);
            if hear_detector {
                self.apply_detector_audition(buf, offset, count, &params);
            }
            offset += count;
        }
        if self.shared.detector_audition_band.load(Ordering::Relaxed) < 0 {
            self.apply_audition(buf, n, &params);
        }
        self.apply_monitor(buf, n);
        self.apply_latency_transition(buf, n);
        self.publish_applied_graph(&params, solo);
        self.params = Some(params);
    }

    #[allow(clippy::too_many_arguments)]
    fn process_segment(&mut self, v: &[f32], buf: &mut [&mut [f32]], off: usize, n: usize, params: &[BandState; NUM_BANDS], solo: bool, linear: bool, sc: Option<(&[f32], &[f32])>) {
        let sr = self.current_sample_rate;
        let settled_bypass = !self.bypass_wet.is_smoothing() && self.bypass_wet.current() <= 1.0e-6;
        if settled_bypass && self.reported_latency == 0 {
            for i in 0..NUM_BANDS {
                let b = &params[i];
                let s = &mut self.smoothers[i];
                s.log_frequency.set_current_and_target(rm::clamp_frequency(b.frequency, sr).ln());
                s.gain_db.set_current_and_target(b.gain_db);
                s.log_q.set_current_and_target(rm::clamp_q(b.q).ln());
                s.wet_mix.set_current_and_target(if is_audible(b, solo) { 1.0 } else { 0.0 });
                self.band_was_dry[i] = s.wet_mix.current() <= 1.0e-6;
            }
            self.output_gain_db.set_current_and_target(v[g::OUTPUT_GAIN]);
            self.input_gain_db.set_current_and_target(v[g::INPUT_GAIN]);
            self.width_percent.set_current_and_target(v[g::STEREO_WIDTH]);
            self.side_linear.set_current_and_target(side_db_to_linear(v[g::SIDE_GAIN]));
            self.pan_position.set_current_and_target(pan_to_position(v[g::OUTPUT_PAN]));
            self.bypass_wet.set_current_and_target(0.0);
            if !self.targets_applied {
                self.apply_band_targets(params, None, true);
                self.targets_applied = true;
            }
            self.bands_settled = false;
            self.was_fully_bypassed = true;
            return;
        }
        if self.was_fully_bypassed {
            for b in self.bands.iter_mut().chain(self.split_tail_bands.iter_mut()) {
                b.reset_state();
            }
            self.was_fully_bypassed = false;
        }
        let main_ch = buf.len().min(2);
        let needs_delayed_dry = self.reported_latency > 0;
        let fade_bypass = self.bypass_wet.is_smoothing() || (needs_delayed_dry && self.bypass_wet.current() < 1.0 - 1.0e-6);
        if fade_bypass && !needs_delayed_dry {
            for (c, ch) in buf.iter().enumerate().take(main_ch) {
                self.dry_input.ch(c)[..n].copy_from_slice(&ch[off..off + n]);
            }
        }
        let any_dynamic = self.any_dynamic;
        // The detectors read the undelayed input: copy it out before the delay line rewrites the buffer.
        let mut det = std::mem::take(&mut self.detector_scratch);
        if any_dynamic || needs_delayed_dry {
            for (c, ch) in buf.iter().enumerate().take(main_ch) {
                det.ch(c)[..n].copy_from_slice(&ch[off..off + n]);
            }
            if main_ch < 2 {
                let (l, r) = (&det.l, &mut det.r);
                r[..n].copy_from_slice(&l[..n]);
            }
        }
        if self.lookahead_samples > 0 && !self.delay_l.is_empty() {
            for (c, ch) in buf.iter().enumerate().take(main_ch) {
                self.dry_input.ch(c)[..n].copy_from_slice(&ch[off..off + n]);
            }
            for i in 0..n {
                self.push_delay(det.l[i], det.r[i]);
                if let Some((l, r)) = sc {
                    self.write_side_delay_slot(l[off + i], r[off + i]);
                }
                buf[0][off + i] = self.read_delay(0, self.lookahead_samples);
                if main_ch > 1 {
                    buf[1][off + i] = self.read_delay(1, self.lookahead_samples);
                }
            }
        } else if needs_delayed_dry {
            let hold_sc = self.split_delay_samples > 0 && sc.is_some();
            for i in 0..n {
                self.push_delay(det.l[i], det.r[i]);
                if hold_sc {
                    if let Some((l, r)) = sc {
                        self.write_side_delay_slot(l[off + i], r[off + i]);
                    }
                }
            }
        }
        if self.split_engaged {
            self.separate_split_streams(v, buf, off, n);
        }
        // Pan and placement follow the values; every other path that sets them uses the same ones.
        if self.fresh {
            for i in 0..NUM_BANDS {
                self.bands[i].set_pan(params[i].pan);
                if self.bands[i].stereo_mode() != params[i].stereo_mode {
                    self.bands[i].set_stereo_mode(params[i].stereo_mode);
                    self.bands[i].reset_state();
                }
            }
        }
        let modulate = !self.bands_settled
            && self.smoothers.iter().any(|s| {
                s.log_frequency.is_smoothing() || s.gain_db.is_smoothing() || s.log_q.is_smoothing() || s.wet_mix.is_smoothing() || s.split_trans_db.is_smoothing() || s.split_tail_db.is_smoothing()
            });
        if !modulate && !any_dynamic {
            // No smoother moves, so skipping them is a no-op, and the band targets are what the
            // bands hold unless something designed them since.
            if !self.targets_applied {
                self.apply_band_targets(params, None, true);
                self.targets_applied = true;
            }
            self.bands_settled = true;
            let mut mixes = [SliceMix::default(); NUM_BANDS];
            for i in 0..NUM_BANDS {
                let w = self.smoothers[i].wet_mix.current();
                mixes[i] = SliceMix { start: w, end: w };
            }
            self.process_bands(v, buf, off, n, &mixes, linear, 0);
            self.add_band_harmonics(buf, off, n, params, &mixes);
        } else {
            self.targets_applied = false;
            self.bands_settled = false;
            // Each band's design inputs at the last interval. Nothing else designs the bands
            // during this loop, and design_band_pair returns at once for inputs it has seen last.
            let mut designed: [Option<[u32; 5]>; NUM_BANDS] = [None; NUM_BANDS];
            let mut pos = 0;
            while pos < n {
                let count = CONTROL_INTERVAL.min(n - pos);
                let mut mixes = [SliceMix::default(); NUM_BANDS];
                let mut gain_offset = [0.0f32; NUM_BANDS];
                for i in 0..NUM_BANDS {
                    let s = &mut self.smoothers[i];
                    mixes[i].start = s.wet_mix.current();
                    let k = count as i32;
                    s.log_frequency.skip(k);
                    s.gain_db.skip(k);
                    s.log_q.skip(k);
                    s.wet_mix.skip(k);
                    s.split_trans_db.skip(k);
                    s.split_tail_db.skip(k);
                    mixes[i].end = s.wet_mix.current();
                }
                if any_dynamic {
                    self.advance_dynamics(params, solo, linear, &det, off, n, pos, count, &mut gain_offset, sc);
                }
                for i in 0..NUM_BANDS {
                    let s = self.smoothers[i];
                    let b = params[i];
                    let frequency = if s.log_frequency.is_smoothing() { s.log_frequency.current().exp() } else { rm::clamp_frequency(b.frequency, sr) };
                    let q = if s.log_q.is_smoothing() { s.log_q.current().exp() } else { rm::clamp_q(b.q) };
                    let gain = (if s.gain_db.is_smoothing() { s.gain_db.current() } else { b.gain_db }) + gain_offset[i];
                    let (trans, tail) = (s.split_trans_db.current(), s.split_tail_db.current());
                    let inputs = [frequency, gain, q, trans, tail].map(f32::to_bits);
                    if designed[i] == Some(inputs) {
                        continue;
                    }
                    designed[i] = Some(inputs);
                    if self.design_band_pair(i, &b, frequency, gain, q, trans, tail) {
                        self.shared.design_updates.fetch_add(1, Ordering::Relaxed);
                    }
                }
                self.process_bands(v, buf, off + pos, count, &mixes, linear, pos);
                self.add_band_harmonics(buf, off + pos, count, params, &mixes);
                pos += count;
            }
        }
        self.detector_scratch = det;
        let show_split = self.split_engaged && self.any_split_bands && !linear;
        self.shared.split_spectrum_active.store(show_split, Ordering::Relaxed);
        if show_split {
            self.push_split_spectrum(n);
        }
        self.apply_width_and_gain(buf, off, n);
        self.apply_wet_tail(v, buf, off, n, params, solo, sc);
        if fade_bypass {
            for i in 0..n {
                let wet = self.bypass_wet.next();
                for c in 0..main_ch {
                    let dry = if needs_delayed_dry { self.read_delay(c, (n - 1 - i) + self.reported_latency) } else { self.dry_input.ch(c)[i] };
                    let s = &mut buf[c][off + i];
                    *s = dry + wet * (*s - dry);
                }
            }
        }
    }

    fn separate_split_streams(&mut self, v: &[f32], buf: &mut [&mut [f32]], off: usize, n: usize) {
        const SOURCE_SCALE: [f32; 5] = [1.0, 0.8, 0.7, 1.1, 1.4];
        let settings = SplitSettings {
            separation: v[g::SPLIT_SEPARATION],
            decay: v[g::SPLIT_DECAY],
            smoothing_ms: v[g::SPLIT_SMOOTHING_MS],
            source_scale: SOURCE_SCALE[(v[g::SPLIT_SOURCE] as i32).clamp(0, 4) as usize],
        };
        let chans = buf.len().clamp(1, 2);
        let left: &[f32] = &buf[0][off..off + n];
        let right: Option<&[f32]> = if chans > 1 { Some(&buf[1][off..off + n]) } else { None };
        let (t, s) = (&mut self.split_trans, &mut self.split_tonal);
        self.split_separator.process(left, right, &mut t.l, &mut t.r, &mut s.l, &mut s.r, n, &settings);
        let (mut tp, mut sp) = (0.0f32, 0.0f32);
        let (mut te, mut se) = (0.0f64, 0.0f64);
        for c in 0..chans {
            let (tt, ss) = if c == 0 { (&self.split_trans.l, &self.split_tonal.l) } else { (&self.split_trans.r, &self.split_tonal.r) };
            for i in 0..n {
                tp = tp.max(tt[i].abs());
                sp = sp.max(ss[i].abs());
                te += tt[i] as f64 * tt[i] as f64;
                se += ss[i] as f64 * ss[i] as f64;
            }
        }
        let pt = self.shared.split_transient_meter.load();
        let ps = self.shared.split_tonal_meter.load();
        self.shared.split_transient_meter.store(if tp > pt { tp } else { pt * 0.92 });
        self.shared.split_tonal_meter.store(if sp > ps { sp } else { ps * 0.92 });
        let total = te + se;
        if total > 1.0e-12 {
            self.shared.split_ratio_meter.store((te / total) as f32);
        }
    }

    fn push_split_spectrum(&mut self, n: usize) {
        let stride = if self.oversampling { 2 } else { 1 };
        let count = n / stride;
        let stereo = self.io_channels > 1;
        let sh = self.shared.clone();
        let rings = [(&sh.split_trans_l, 0usize, true), (&sh.split_trans_r, if stereo { 1 } else { 0 }, true), (&sh.split_tonal_l, 0, false), (&sh.split_tonal_r, if stereo { 1 } else { 0 }, false)];
        for (ring, ch, trans) in rings {
            let src: &Vec<f32> = match (trans, ch) {
                (true, 0) => &self.split_trans.l,
                (true, _) => &self.split_trans.r,
                (false, 0) => &self.split_tonal.l,
                (false, _) => &self.split_tonal.r,
            };
            if stride == 1 {
                ring.push_samples(&src[..count]);
            } else {
                for i in 0..count {
                    self.mono_scratch[i] = src[i * stride];
                }
                ring.push_samples(&self.mono_scratch[..count]);
            }
        }
    }

    /// The bands of one chain, or of the split's two paths side by side, over their channels.
    #[allow(clippy::type_complexity)]
    fn run_band_chain(chains: [Option<(&mut [EqBand], &mut [bool; NUM_BANDS], &mut [f32], Option<&mut [f32]>)>; 2], mixes: &[SliceMix; NUM_BANDS]) {
        let ramp = |s: f32, e: f32| (!(s >= 1.0 - 1.0e-6 && e >= 1.0 - 1.0e-6)).then_some((s, e));
        let mut links = [[Link { band: 0, mode: StereoMode::Left, ramp: [None; 2] }; NUM_BANDS]; 2];
        let mut io = [None, None];
        for ((c, links), io) in chains.into_iter().zip(&mut links).zip(&mut io) {
            let Some((chain, was_dry, left, right)) = c else { continue };
            let mut count = 0;
            for i in 0..NUM_BANDS {
                let (s, e) = (mixes[i].start, mixes[i].end);
                if s <= 1.0e-6 && e <= 1.0e-6 {
                    was_dry[i] = true;
                    continue;
                }
                let band = &mut chain[i];
                if was_dry[i] {
                    band.reset_state();
                }
                was_dry[i] = false;
                let mode = if right.is_some() { band.stereo_mode() } else { StereoMode::Left };
                let ramps = if matches!(mode, StereoMode::Stereo | StereoMode::MidSide) {
                    let (wa, wb) = rm::pan_weights(band.pan());
                    [ramp(s * wa as f32, e * wa as f32), ramp(s * wb as f32, e * wb as f32)]
                } else {
                    [ramp(s, e), None]
                };
                links[count] = Link { band: i, mode, ramp: ramps };
                count += 1;
            }
            *io = Some(ChainIo { bands: chain, links: &links[..count], left, right });
        }
        EqBand::process_chains(io);
    }

    #[allow(clippy::too_many_arguments)]
    fn process_bands(&mut self, v: &[f32], buf: &mut [&mut [f32]], off: usize, n: usize, mixes: &[SliceMix; NUM_BANDS], linear: bool, seg_pos: usize) {
        let chans = buf.len().min(2);
        if linear {
            let (a, b) = buf.split_at_mut(1);
            let right = if chans > 1 { Some(&mut b[0][off..off + n]) } else { None };
            self.linear_phase.process(&mut a[0][off..off + n], right);
            return;
        }
        if !self.split_engaged {
            let (a, b) = buf.split_at_mut(1);
            let right = if chans > 1 { Some(&mut b[0][off..off + n]) } else { None };
            Self::run_band_chain([Some((&mut self.bands, &mut self.band_was_dry, &mut a[0][off..off + n], right)), None], mixes);
            return;
        }
        {
            let (Stereo { l: tl, r: tr }, Stereo { l: sl, r: sr }) = (&mut self.split_trans, &mut self.split_tonal);
            let span = seg_pos..seg_pos + n;
            let (tr, sr) = if chans > 1 { (Some(&mut tr[span.clone()]), Some(&mut sr[span.clone()])) } else { (None, None) };
            let trans = (&mut self.bands[..], &mut self.band_was_dry, &mut tl[span.clone()], tr);
            let tonal = (&mut self.split_tail_bands[..], &mut self.tail_was_dry, &mut sl[span], sr);
            Self::run_band_chain([Some(trans), Some(tonal)], mixes);
        }
        let solo_mode = v[g::SPLIT_SOLO] as i32;
        let tg = if solo_mode == 2 { 0.0 } else { 1.0 };
        let sg = if solo_mode == 1 { 0.0 } else { 1.0 };
        for i in 0..n {
            buf[0][off + i] = tg * self.split_trans.l[seg_pos + i] + sg * self.split_tonal.l[seg_pos + i];
        }
        if chans > 1 {
            for i in 0..n {
                buf[1][off + i] = tg * self.split_trans.r[seg_pos + i] + sg * self.split_tonal.r[seg_pos + i];
            }
        }
    }

    /// Each band's harmonics, made from the signal after the whole EQ.
    fn add_band_harmonics(&mut self, buf: &mut [&mut [f32]], off: usize, n: usize, params: &[BandState; NUM_BANDS], mixes: &[SliceMix; NUM_BANDS]) {
        if !self.latched.band_harmonics {
            return;
        }
        let settings: [HarmonicSettings; NUM_BANDS] = std::array::from_fn(|i| {
            let (b, band, mix) = (&params[i], &self.bands[i], mixes[i].end);
            let gains = match b.stereo_mode {
                StereoMode::Stereo | StereoMode::MidSide if buf.len() > 1 => {
                    let (wa, wb) = rm::pan_weights(b.pan);
                    [mix * wa as f32, mix * wb as f32]
                }
                _ => [mix; 2],
            };
            HarmonicSettings { amounts: b.harmonics, range: harmonic_range(b.ty), frequency: band.frequency(), q: band.q(), mode: b.stereo_mode, gains }
        });
        let (a, b) = buf.split_at_mut(1);
        self.band_harmonics.process(&mut a[0][off..off + n], b.first_mut().map(|r| &mut r[off..off + n]), &settings);
    }

    fn apply_width_and_gain(&mut self, buf: &mut [&mut [f32]], off: usize, n: usize) {
        let chans = buf.len().min(2);
        let stereo = chans >= 2;
        let moves = self.width_percent.is_smoothing() || self.side_linear.is_smoothing() || (self.width_percent.current() - 100.0).abs() > 0.01 || (self.side_linear.current() - 1.0).abs() > 1.0e-6;
        if stereo && moves {
            for i in 0..n {
                let w = (if self.width_percent.is_smoothing() { self.width_percent.next() } else { self.width_percent.current() }) / 100.0;
                let ss = if self.side_linear.is_smoothing() { self.side_linear.next() } else { self.side_linear.current() };
                let (l, r) = (buf[0][off + i], buf[1][off + i]);
                let m = 0.5 * (l + r);
                let s = 0.5 * (l - r) * w * ss;
                buf[0][off + i] = m + s;
                buf[1][off + i] = m - s;
            }
        }
        let pan_moves = self.pan_position.is_smoothing() || self.pan_position.current().abs() > 1.0e-6;
        if stereo && pan_moves {
            for i in 0..n {
                let p = if self.pan_position.is_smoothing() { self.pan_position.next() } else { self.pan_position.current() };
                buf[0][off + i] *= (1.0 - p).min(1.0);
                buf[1][off + i] *= (1.0 + p).min(1.0);
            }
        }
        if self.output_gain_db.is_smoothing() {
            for i in 0..n {
                let gain = rm::db_to_gain(self.output_gain_db.next()) as f32;
                for ch in buf.iter_mut().take(chans) {
                    ch[off + i] *= gain;
                }
            }
        } else {
            let gain = self.output_gain.gain(self.output_gain_db.current());
            if (gain - 1.0).abs() > 1.0e-6 {
                for ch in buf.iter_mut().take(chans) {
                    for s in ch[off..off + n].iter_mut() {
                        *s *= gain;
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_wet_tail(&mut self, v: &[f32], buf: &mut [&mut [f32]], off: usize, n: usize, params: &[BandState; NUM_BANDS], solo: bool, sc: Option<(&[f32], &[f32])>) {
        let chans = buf.len().min(2);
        let sr = self.current_sample_rate;
        if v[g::AUTO_GAIN] > 0.5 {
            const PROBES: [f64; 7] = [80.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0];
            let mut key: AutoGainKey = ([(FilterType::Bell, 0, 0, 0, 0); NUM_BANDS], 0, sr.to_bits());
            for b in params.iter().filter(|b| is_audible(b, solo)) {
                key.0[key.1] = (b.ty, b.frequency.to_bits(), b.gain_db.to_bits(), b.q.to_bits(), b.slope_db);
                key.1 += 1;
            }
            let comp = match &self.auto_gain {
                Some((k, comp)) if *k == key => *comp,
                _ => {
                    let mut count = 0;
                    for b in params.iter().filter(|b| is_audible(b, solo)) {
                        self.auto_gain_designs[count] = rm::design_band(b.ty, b.frequency, b.gain_db, b.q, b.slope_db, sr);
                        count += 1;
                    }
                    let mut sum = 0.0;
                    for f in PROBES {
                        let mut m = 1.0;
                        for d in &self.auto_gain_designs[..count] {
                            m *= rm::designed_magnitude(d, f, sr);
                        }
                        sum += m;
                    }
                    let comp = ((PROBES.len() as f64 / sum.max(1.0e-6)) as f32).clamp(0.25, 4.0);
                    self.auto_gain = Some((key, comp));
                    comp
                }
            };
            for ch in buf.iter_mut().take(chans) {
                for s in ch[off..off + n].iter_mut() {
                    *s *= comp;
                }
            }
        }
        if self.latched.drive {
            if v[g::DRIVE] > 1.0e-4 {
                self.held_drive = v[g::DRIVE];
            }
            let (a, b) = buf.split_at_mut(1);
            let mut chs: [&mut [f32]; 2] = [&mut a[0][off..off + n], &mut []];
            if chans > 1 {
                chs[1] = &mut b[0][off..off + n];
            }
            self.saturator.process(&mut chs[..chans], self.held_drive);
        }
        if self.latched.output_harmonics {
            let whole = HarmonicSettings { amounts: output_harmonics(v), range: Range::Whole, frequency: 1000.0, q: 1.0, mode: StereoMode::Stereo, gains: [1.0; 2] };
            let (a, b) = buf.split_at_mut(1);
            self.output_harmonics.process(&mut a[0][off..off + n], b.first_mut().map(|r| &mut r[off..off + n]), &[whole]);
        }
        self.shared.spectral_active.store(self.latched.spectral, Ordering::Relaxed);
        if self.latched.spectral {
            if v[g::SPECTRAL_AMOUNT] > 1.0e-4 {
                self.held_spectral_amount = v[g::SPECTRAL_AMOUNT];
            }
            let mut s = ResSettings {
                depth: self.held_spectral_amount,
                floor_db: v[g::SPECTRAL_THRESH],
                centre_hz: v[g::SPECTRAL_FREQ],
                width_octaves: v[g::SPECTRAL_OCT],
                sharpness: v[g::SPECTRAL_SHARP],
                selectivity: v[g::SPECTRAL_SELECT],
                attack: v[g::SPECTRAL_ATTACK],
                release: v[g::SPECTRAL_RELEASE],
                mix: v[g::SPECTRAL_MIX],
                link: v[g::SPECTRAL_LINK],
                hard: v[g::SPECTRAL_HARD] > 0.5,
                delta: v[g::SPECTRAL_DELTA] > 0.5,
                mid_side: v[g::SPECTRAL_M_S] > 0.5,
                ..Default::default()
            };
            for i in 0..NUM_BANDS {
                if s.focus_count >= MAX_FOCUS {
                    break;
                }
                let amount = v[bp(i, bk::SUPPRESS)];
                if amount.abs() < 0.005 || v[bp(i, bk::ACTIVE)] < 0.5 {
                    continue;
                }
                s.focus[s.focus_count] = Focus { hz: v[bp(i, bk::FREQ)], amount, q: v[bp(i, bk::Q)] };
                s.focus_count += 1;
            }
            let keyed = v[g::SPECTRAL_SIDECHAIN] > 0.5;
            let (kl, kr) = match (keyed, sc) {
                (true, Some((l, r))) => (Some(&l[off..off + n]), Some(&r[off..off + n])),
                _ => (None, None),
            };
            let (a, b) = buf.split_at_mut(1);
            let right = if chans > 1 { Some(&mut b[0][off..off + n]) } else { None };
            self.spectral.process(&mut a[0][off..off + n], right, n, &s, kl, kr);
        }
        if v[g::POLARITY] > 0.5 {
            for ch in buf.iter_mut().take(chans) {
                for s in ch[off..off + n].iter_mut() {
                    *s = -*s;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_dynamics(&mut self, params: &[BandState; NUM_BANDS], solo: bool, linear: bool, det: &Stereo, seg_off: usize, seg_n: usize, pos: usize, count: usize, gain_offset: &mut [f32; NUM_BANDS], sc: Option<(&[f32], &[f32])>) {
        let sr = self.current_sample_rate;
        let mut dynamic = [0; NUM_BANDS];
        let mut found = 0;
        for i in 0..NUM_BANDS {
            gain_offset[i] = 0.0;
            let b = &params[i];
            if !b.dynamic || !rm::supports_dynamics(b.ty) || !is_audible(b, solo) {
                self.shared.dyn_gain_db[i].store(0.0);
                continue;
            }
            dynamic[found] = i;
            found += 1;
        }
        // Four bands at a time share the detector loop, a band per vector lane.
        let mut delayed_input = [[[0.0f32; CONTROL_INTERVAL]; 2]; 4];
        for group in dynamic[..found].chunks(4) {
            let none = Inputs { left: &[], right: &[], mix: Mix::Energy, rel_left: None, rel_right: None, rel_mix: Mix::Energy };
            let mut bands = [(0, none, DynSettings::default()); 4];
            for ((slot, &i), [delayed_l, delayed_r]) in bands.iter_mut().zip(group).zip(delayed_input.iter_mut()) {
                let b = &params[i];
                let s = &self.smoothers[i];
                let frequency = if s.log_frequency.is_smoothing() { s.log_frequency.current().exp() } else { rm::clamp_frequency(b.frequency, sr) };
                let q = if s.log_q.is_smoothing() { s.log_q.current().exp() } else { rm::clamp_q(b.q) };
                let df = if b.dyn_det_link { frequency } else { rm::clamp_frequency(b.dyn_det_freq, sr) };
                let dq = if b.dyn_det_link { q } else { rm::clamp_q(b.dyn_det_q) };
                self.dynamics[i].set_trigger_filter(df as f64, dq as f64);
                self.dynamics[i].set_relative_filter(rm::clamp_frequency(b.dyn_rel_freq, sr) as f64, rm::clamp_q(b.dyn_rel_q) as f64);
                let external = b.dyn_source == 5 && sc.is_some();
                let mut left: &[f32] = &det.l[pos..pos + count];
                let mut right: &[f32] = &det.r[pos..pos + count];
                if (self.lookahead_samples > 0 || self.split_delay_samples > 0) && !self.delay_l.is_empty() {
                    let lead = ((b.dyn_lookahead_ms as f64 * 0.001 * sr).round() as i64).clamp(0, self.lookahead_samples as i64) as usize;
                    let extra = self.lookahead_samples - lead + self.split_delay_samples;
                    // read_line for ages oldest..oldest-count+1, one or two copies instead of a division per sample.
                    let read_run = |line: &[f32], out: &mut [f32]| {
                        let oldest = (seg_n - 1 - pos) + extra;
                        if line.len() <= oldest {
                            for (k, o) in out.iter_mut().enumerate() {
                                *o = Self::read_line(line, self.delay_write, oldest - k);
                            }
                            return;
                        }
                        let start = (self.delay_write as i64 - 1 - oldest as i64).rem_euclid(line.len() as i64) as usize;
                        let first = out.len().min(line.len() - start);
                        let (head, tail) = out.split_at_mut(first);
                        head.copy_from_slice(&line[start..start + first]);
                        tail.copy_from_slice(&line[..tail.len()]);
                    };
                    let (from_l, from_r) = if external { (&self.side_delay_l, &self.side_delay_r) } else { (&self.delay_l, &self.delay_r) };
                    read_run(from_l, &mut delayed_l[..count]);
                    read_run(from_r, &mut delayed_r[..count]);
                    left = &delayed_l[..count];
                    right = &delayed_r[..count];
                } else if external {
                    if let Some((l, r)) = sc {
                        left = &l[seg_off + pos..seg_off + pos + count];
                        right = &r[seg_off + pos..seg_off + pos + count];
                    }
                }
                let mix = if external {
                    Mix::Energy
                } else {
                    match b.dyn_source {
                        1 => Mix::Left,
                        2 => Mix::Right,
                        3 => Mix::Mid,
                        4 => Mix::Side,
                        _ => match b.stereo_mode {
                            StereoMode::Left => Mix::Left,
                            StereoMode::Right => Mix::Right,
                            StereoMode::Mid => Mix::Mid,
                            StereoMode::Side => Mix::Side,
                            _ => Mix::Energy,
                        },
                    }
                };
                let rel_mix = match b.dyn_rel_source {
                    1 => Mix::Left,
                    2 => Mix::Right,
                    3 => Mix::Mid,
                    4 => Mix::Side,
                    _ => Mix::Energy,
                };
                let (rel_left, rel_right) = match (b.dyn_rel_source == 5, sc) {
                    (true, Some((l, r))) => (Some(&l[seg_off + pos..seg_off + pos + count]), Some(&r[seg_off + pos..seg_off + pos + count])),
                    _ => (None, None),
                };
                let settings = DynSettings {
                    threshold_db: b.dyn_threshold_db,
                    knee_db: b.dyn_knee_db,
                    attack_ms: b.dyn_attack_ms,
                    release_ms: b.dyn_release_ms,
                    transient_percent: b.dyn_transient,
                    automatic: b.dyn_auto,
                    relative_percent: b.dyn_relative,
                    relative_free: b.dyn_rel_free,
                    modern: b.dyn_below_on || b.dyn_above_on,
                    below_on: b.dyn_below_on,
                    below_range_db: b.dyn_below_range_db,
                    below_ratio: b.dyn_below_ratio,
                    above_on: b.dyn_above_on,
                    above_range_db: b.dyn_above_range_db,
                    above_ratio: b.dyn_above_ratio,
                    action: b.dyn_action,
                    range_db: b.dyn_range_db,
                };
                *slot = (i, Inputs { left, right, mix, rel_left, rel_right, rel_mix }, settings);
            }
            let bands = &bands[..group.len()];
            let mut offsets = [0.0; 4];
            DynamicsEngine::advance_lanes(&mut self.dynamics, bands, &mut offsets);
            for (&(i, ..), off_db) in bands.iter().zip(offsets) {
                self.shared.dyn_threshold_db[i].store(self.dynamics[i].last_threshold_db());
                self.shared.dyn_envelope_db[i].store(self.dynamics[i].envelope_db());
                if !linear {
                    gain_offset[i] = off_db;
                    self.shared.dyn_gain_db[i].store(off_db);
                }
            }
        }
    }

    fn apply_detector_audition(&mut self, buf: &mut [&mut [f32]], off: usize, n: usize, params: &[BandState; NUM_BANDS]) {
        let idx = self.shared.detector_audition_band.load(Ordering::Relaxed);
        if !(0..NUM_BANDS as i32).contains(&idx) || n == 0 {
            return;
        }
        let sr = self.current_sample_rate;
        let b = &params[idx as usize];
        let f = if b.dyn_det_link { rm::clamp_frequency(b.frequency, sr) } else { rm::clamp_frequency(b.dyn_det_freq, sr) };
        let q = if b.dyn_det_link { rm::clamp_q(b.q) } else { rm::clamp_q(b.dyn_det_q) };
        self.detector_monitor.apply_if_changed(FilterType::BandPass, f, 0.0, q, 12);
        for (c, ch) in buf.iter_mut().enumerate().take(2) {
            ch[off..off + n].copy_from_slice(&self.audition_capture.ch(c)[..n]);
            self.detector_monitor.process_channel(&mut ch[off..off + n], c);
        }
    }

    fn apply_audition(&mut self, buf: &mut [&mut [f32]], n: usize, params: &[BandState; NUM_BANDS]) {
        let idx = self.shared.audition_band.load(Ordering::Relaxed);
        if !(0..NUM_BANDS as i32).contains(&idx) {
            return;
        }
        let sr = self.current_sample_rate;
        let b = &params[idx as usize];
        let ty = match b.ty {
            FilterType::LowCut => FilterType::HighCut,
            FilterType::HighCut => FilterType::LowCut,
            _ => FilterType::BandPass,
        };
        let slope = if ty == FilterType::BandPass { rm::encode_slope_norm(0.5) } else { b.slope_db };
        self.audition_band.apply_if_changed(ty, rm::clamp_frequency(b.frequency, sr), 0.0, rm::clamp_q(b.q), slope);
        for (c, ch) in buf.iter_mut().enumerate().take(2) {
            self.audition_band.process_channel(&mut ch[..n], c);
        }
    }

    fn apply_monitor(&mut self, buf: &mut [&mut [f32]], n: usize) {
        let mode = self.shared.monitor_mode.load(Ordering::Relaxed);
        if mode == 0 {
            return;
        }
        let stereo = buf.len() > 1;
        for i in 0..n {
            let a = buf[0][i];
            let b = if stereo { buf[1][i] } else { a };
            let mid = 0.5 * (a + b);
            let side = 0.5 * (a - b);
            let (ol, or) = match mode {
                1 => (a, a),
                2 => (b, b),
                3 => (mid, mid),
                4 => (side, side),
                _ => (a, b),
            };
            buf[0][i] = ol;
            if stereo {
                buf[1][i] = or;
            }
        }
    }

    /// Both channels in one pass (a mono block measures its one channel twice and stores it once):
    /// two independent sums, each still added in sample order.
    fn update_input_meters(&mut self, buf: &[&mut [f32]], n: usize) {
        let chans = buf.len().min(2);
        let (mut peak, mut sum) = ([0.0f32; 2], [0.0f64; 2]);
        for (&a, &b) in buf[0][..n].iter().zip(&buf[chans - 1][..n]) {
            peak = [peak[0].max(a.abs()), peak[1].max(b.abs())];
            sum[0] += a as f64 * a as f64;
            sum[1] += b as f64 * b as f64;
        }
        self.store_input_meters(chans, peak, sum, n);
    }

    fn store_input_meters(&self, chans: usize, peak: [f32; 2], sum: [f64; 2], n: usize) {
        for c in 0..chans {
            self.shared.input_peak[c].store(peak[c]);
            if peak[c] > self.shared.input_max_peak.load() {
                self.shared.input_max_peak.store(peak[c]);
            }
            self.shared.input_rms[c].store((sum[c] / n.max(1) as f64).sqrt() as f32);
        }
    }

    /// The output meters; with `input_meters`, also the input meters of `input_copy`.
    fn update_meters(&mut self, buf: &[&mut [f32]], n: usize, input_meters: bool) {
        let chans = buf.len().min(2);
        let state = [self.shared.meter_peak[0].load(), self.shared.meter_peak[chans - 1].load()];
        let (l, r) = (&buf[0][..n], &buf[chans - 1][..n]);
        let ((state, block_peak, sum), (in_peak, in_sum)) = if input_meters {
            let input = (&self.input_copy.l[..n], if chans > 1 { &self.input_copy.r[..n] } else { &self.input_copy.l[..n] });
            meter_pass::<true>(l, r, input, state, self.meter_release)
        } else {
            (output_meter_pass(l, r, state, self.meter_release), ([0.0; 2], [0.0; 2]))
        };
        if input_meters {
            self.store_input_meters(chans, in_peak, in_sum, n);
        }
        for c in 0..chans {
            self.shared.meter_peak[c].store(state[c]);
            self.shared.meter_rms[c].store((sum[c] / n.max(1) as f64).sqrt() as f32);
            if block_peak[c] > self.shared.meter_max_peak.load() {
                self.shared.meter_max_peak.store(block_peak[c]);
            }
            if block_peak[c] >= 0.999 {
                self.shared.meter_clipped.store(true, Ordering::Relaxed);
            }
        }
    }

    fn push_analyzer(&self, post: bool, buf: &[&mut [f32]], n: usize) {
        let (l, r) = if post { (&self.shared.post_l, &self.shared.post_r) } else { (&self.shared.pre_l, &self.shared.pre_r) };
        l.push_samples(&buf[0][..n]);
        r.push_samples(&buf[buf.len().min(2) - 1][..n]);
    }

    fn submit_linear_phase_request(&mut self, params: &[BandState; NUM_BANDS], solo: bool, v: &[f32]) {
        let mode = self.latched.mode;
        if mode == 0 {
            return;
        }
        const CROSSOVER: [f64; 5] = [500.0, 1000.0, 2000.0, 4000.0, 8000.0];
        let sr = self.current_sample_rate;
        let mut r = CurveRequest {
            target: match mode {
                2 => Target::Analog,
                3 => Target::Mixed,
                4 => Target::AnalogZeroLatency,
                _ => Target::Linear,
            },
            crossover_hz: CROSSOVER[(v[g::MIX_CROSSOVER] as i32).clamp(0, 4) as usize],
            sample_rate: sr,
            fft_order: self.latched.lp_order,
            mono: self.io_channels < 2,
            window_shape: v[g::WINDOW_SHAPE] as i32,
            window_parameter: v[g::WINDOW_PARAMETER],
            impulse_padding: v[g::IMPULSE_PADDING] as i32,
            ..Default::default()
        };
        let (mut omits_dyn, mut omits_ap) = (false, false);
        for b in params.iter() {
            if r.count >= GRAPH_BAND_COUNT {
                break;
            }
            if !is_audible(b, solo) {
                continue;
            }
            if !rm::supported_in_linear_phase(b.ty) {
                omits_ap = true;
                continue;
            }
            if b.dynamic && rm::supports_dynamics(b.ty) {
                omits_dyn = true;
                continue;
            }
            let d = &mut r.bands[r.count];
            r.count += 1;
            d.ty = b.ty;
            d.placement = b.stereo_mode;
            d.pan = b.pan;
            d.frequency = rm::clamp_frequency(b.frequency, sr);
            d.gain_db = b.gain_db;
            d.q = rm::clamp_q(b.q);
            d.slope_db = b.slope_db;
            d.phase = b.phase;
            d.audible = true;
        }
        self.shared.lp_omits_dynamics.store(omits_dyn, Ordering::Relaxed);
        self.shared.lp_omits_all_pass.store(omits_ap, Ordering::Relaxed);
        if self.last_curve_request.as_ref() == Some(&r) && !self.curve_submit_pending {
            return;
        }
        if self.linear_phase.try_submit(&r) {
            self.last_curve_request = Some(r);
            self.curve_submit_pending = false;
        } else {
            self.curve_submit_pending = true;
        }
        self.shared.lp_designs.store(self.linear_phase.completed_designs(), Ordering::Relaxed);
    }

    fn publish_applied_graph(&mut self, params: &[BandState; NUM_BANDS], solo: bool) {
        self.shared.lp_designs.store(self.linear_phase.completed_designs(), Ordering::Relaxed);
        // Unchanged inputs rebuild the same snapshot; republish it only if someone else (the other
        // engine, the editor's idle graph) published since.
        let all = self.graph_dirty;
        if !all && !self.graph_band_dirty.contains(&true) && self.shared.graph_generation.load(Ordering::Acquire) == self.graph_seen {
            return;
        }
        self.graph_dirty = false;
        let dirty = std::mem::replace(&mut self.graph_band_dirty, [false; NUM_BANDS]);
        let snap = &mut self.graph_scratch;
        snap.sample_rate = self.current_sample_rate;
        for i in 0..NUM_BANDS {
            // The values and every other design are as the last build left them.
            if !all && !dirty[i] {
                continue;
            }
            let b = &params[i];
            let d = &mut snap.bands[i];
            d.commanded_active = b.active;
            d.audible = is_audible(b, solo);
            d.ty = b.ty;
            d.stereo_mode = b.stereo_mode;
            d.pan = b.pan;
            d.split_on = b.split_on;
            d.split_trans_db = b.split_trans_db;
            d.split_tail_db = b.split_tail_db;
            d.target_frequency = b.frequency;
            d.target_gain_db = b.gain_db;
            d.applied_frequency = self.bands[i].frequency();
            d.applied_gain_db = self.bands[i].gain();
            d.applied_q = self.bands[i].q();
            d.slope_db = b.slope_db;
            if d.audible {
                d.stage_count = self.bands[i].export_stages(&mut d.stages);
                if self.split_flags[i] {
                    let tc = self.split_tail_bands[i].export_stages(&mut d.tail_stages);
                    if tc != d.stage_count {
                        d.tail_stages = d.stages;
                    }
                } else {
                    d.tail_stages = d.stages;
                }
            } else {
                d.stage_count = 0;
            }
        }
        // Count before publishing: an idle graph the editor publishes meanwhile counts after it.
        self.graph_seen = self.shared.graph_generation.fetch_add(1, Ordering::Release) + 1;
        self.shared.graph.publish(**snap);
    }

    pub fn latency(&self) -> usize {
        self.reported_latency_base
    }

    #[doc(hidden)]
    pub fn hold_kernel_designs(&self, hold: bool) {
        self.linear_phase.hold_designs(hold);
    }

    #[doc(hidden)]
    pub fn kernel_designs_settled(&self) -> bool {
        self.linear_phase.designs_settled()
    }
}

/// buildIdleGraph: the graph from parameters alone, for when the audio is not running.
pub fn build_idle_graph(values: &[f32], sample_rate: f64) -> GraphSnapshot {
    let mut snap = GraphSnapshot { sample_rate, ..Default::default() };
    let mut params = [BandState::default(); NUM_BANDS];
    read_bands(values, &mut params);
    let solo = any_solo(&params);
    for i in 0..NUM_BANDS {
        let b = &params[i];
        let d = &mut snap.bands[i];
        d.commanded_active = b.active;
        d.audible = is_audible(b, solo);
        d.ty = b.ty;
        d.stereo_mode = b.stereo_mode;
        d.pan = b.pan;
        d.split_on = b.split_on;
        d.split_trans_db = b.split_trans_db;
        d.split_tail_db = b.split_tail_db;
        d.target_frequency = b.frequency;
        d.target_gain_db = b.gain_db;
        d.slope_db = b.slope_db;
        let split = b.split_on && b.active;
        let designed = rm::design_band(b.ty, b.frequency, b.gain_db + if split { b.split_trans_db } else { 0.0 }, b.q, b.slope_db, sample_rate);
        d.applied_frequency = designed.frequency;
        d.applied_gain_db = designed.gain_db;
        d.applied_q = designed.q;
        if !d.audible {
            continue;
        }
        d.stage_count = designed.stage_count;
        for s in 0..designed.stage_count {
            d.stages[s] = rm::normalize_biquad(&designed.raw[s]);
        }
        if split {
            let tail = rm::design_band(b.ty, b.frequency, b.gain_db + b.split_tail_db, b.q, b.slope_db, sample_rate);
            for s in 0..designed.stage_count {
                d.tail_stages[s] = rm::normalize_biquad(&tail.raw[s.min(tail.stage_count.saturating_sub(1))]);
            }
        } else {
            d.tail_stages = d.stages;
        }
    }
    snap
}

/// Envelope readout helper for the editor.
pub fn env_db(g: f32) -> f32 {
    gain_to_db(g, -100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One channel of the output meters computed sample by sample, as before the fold.
    fn per_sample(x: &[f32], mut state: f32, release: f32) -> (f32, f32, f64) {
        let (mut peak, mut sum) = (0.0f32, 0.0f64);
        for &s in x {
            let m = s.abs();
            peak = peak.max(m);
            state = m.max(state * release);
            sum += s as f64 * s as f64;
        }
        (state, peak, sum)
    }

    #[test]
    fn folded_output_meter_is_bit_exact_with_the_per_sample_recurrence() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for ftz in [false, true] {
            let _guard = ftz.then(openplugin::core::DenormalGuard::new);
            for trial in 0..20_000 {
                let release = [0.1f64.powf(1.0 / (0.35 * 48000.0)) as f32, 0.1f64.powf(1.0 / (0.35 * 22050.0)) as f32, 0.5, 0.97][trial % 4];
                // Audio, silence, signed zeros, subnormals and loud peaks, from states that decay
                // into the subnormal range.
                let n = (rnd() % 80) as usize;
                let mut sample = || match rnd() % 8 {
                    0 | 1 => 0.0,
                    2 => -0.0,
                    3 => f32::from_bits((rnd() % 0x0080_0000) as u32) * if rnd() % 2 == 0 { 1.0 } else { -1.0 },
                    4 => 4.0e-38 * (rnd() % 1000) as f32 / 1000.0,
                    5 => 8.0,
                    _ => (rnd() % 2_000_001) as f32 / 1_000_000.0 - 1.0,
                };
                let l: Vec<f32> = (0..n).map(|_| sample()).collect();
                let r: Vec<f32> = (0..n).map(|_| sample()).collect();
                let state = [[0.0, 1.0, 3.0e-38, 1.2e-38][trial % 4], f32::from_bits((rnd() % 0x3f80_0000) as u32)];
                let (s, p, q) = output_meter_pass(&l, &r, state, release);
                for (c, x) in [&l, &r].into_iter().enumerate() {
                    let (ws, wp, wq) = per_sample(x, state[c], release);
                    assert_eq!((s[c].to_bits(), p[c].to_bits(), q[c].to_bits()), (ws.to_bits(), wp.to_bits(), wq.to_bits()), "trial {trial}, ftz {ftz}, channel {c}");
                }
                // The input meters taken in the same pass: the output's as above, the input's as
                // update_input_meters' own loop takes them.
                let (x, y): (Vec<f32>, Vec<f32>) = (r.iter().rev().copied().collect(), l.iter().map(|v| v * -3.0).collect());
                let ((s2, p2, q2), (ip, is)) = meter_pass::<true>(&l, &r, (&x, &y), state, release);
                assert_eq!((s2.map(f32::to_bits), p2.map(f32::to_bits), q2.map(f64::to_bits)), (s.map(f32::to_bits), p.map(f32::to_bits), q.map(f64::to_bits)), "trial {trial}, ftz {ftz}");
                let (mut wp, mut ws) = ([0.0f32; 2], [0.0f64; 2]);
                for (&a, &b) in x.iter().zip(&y) {
                    wp = [wp[0].max(a.abs()), wp[1].max(b.abs())];
                    ws[0] += a as f64 * a as f64;
                    ws[1] += b as f64 * b as f64;
                }
                assert_eq!((ip.map(f32::to_bits), is.map(f64::to_bits)), (wp.map(f32::to_bits), ws.map(f64::to_bits)), "trial {trial}, ftz {ftz}");
            }
        }
    }

    #[test]
    fn prepare_publishes_the_latency_of_the_engine_in_use() {
        use openplugin::prelude::*;
        for os in [0.0, 1.0] {
            let mut plugin = crate::OpenEQ::default();
            plugin.set_param_index(crate::params::hp(0, 0), 50.0);
            plugin.set_param_index(crate::params::bp(0, crate::params::band::ACTIVE), 1.0);
            plugin.set_param_index(crate::params::hp_out(0), 50.0);
            plugin.set_param_index(g::OVERSAMPLE2X, os);
            plugin.prepare(48000.0, 512, 2);
            assert!(plugin.latency() > 0);
            assert_eq!(plugin.engine.shared.reported_latency.load(Ordering::Relaxed) as usize, plugin.latency());
        }
    }

    /// A host reset during playback with split on: the next block must latch again, so split is
    /// engaged and the latency is what it was before the reset.
    #[test]
    fn a_reset_during_playback_keeps_split_engaged_at_the_same_latency() {
        use openplugin::prelude::*;
        let mut plugin = crate::OpenEQ::default();
        plugin.set_param("processingMode", 0.0);
        plugin.set_param("b0_splitOn", 1.0);
        plugin.prepare(48000.0, 512, 2);
        let block = |plugin: &mut crate::OpenEQ| {
            let mut buffers = vec![vec![0.1f32; 512]; 2];
            let mut io: Vec<&mut [f32]> = buffers.iter_mut().map(|c| c.as_mut_slice()).collect();
            plugin.process(&mut io, 512);
        };
        for _ in 0..4 {
            block(&mut plugin);
        }
        let before = (plugin.engine.split_engaged, plugin.engine.reported_latency, plugin.latency());
        assert!(before.0 && before.2 > 0, "split is on before the reset: {before:?}");
        plugin.reset();
        block(&mut plugin);
        assert_eq!((plugin.engine.split_engaged, plugin.engine.reported_latency, plugin.latency()), before, "after a reset during playback");
    }
}
