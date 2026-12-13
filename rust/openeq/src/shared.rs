//! State shared between the audio thread, the state code and the editor (RT-7: atomics, Seqlocks
//! and lock-free rings only on the audio side; the controller mutex is for non-audio threads).

use crate::dsp::analyzer_ring::AnalyzerRing;
use crate::dsp::resonance::ReductionDisplay;
use crate::dsp::response_model::GraphSnapshot;
use crate::params::{NUM_BANDS, PARAM_COUNT};
use openplugin::core::Seqlock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub const fn new_const(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    pub fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    #[inline]
    pub fn load(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
    #[inline]
    pub fn store(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed)
    }
}

/// Edits that another instance's window made to this one while this one had no editor host.
/// One slot per parameter, as the JUCE build's relay slots; the audio thread drains them.
pub struct Mailbox {
    pub values: Vec<AtomicF32>,
    pub flags: Vec<AtomicBool>,
    pub pending: AtomicBool,
}

impl Mailbox {
    fn new() -> Self {
        Self { values: (0..PARAM_COUNT).map(|_| AtomicF32::new(0.0)).collect(), flags: (0..PARAM_COUNT).map(|_| AtomicBool::new(false)).collect(), pending: AtomicBool::new(false) }
    }
    pub fn post(&self, index: usize, plain: f32) {
        if index < PARAM_COUNT {
            self.values[index].store(plain);
            self.flags[index].store(true, Ordering::Release);
            self.pending.store(true, Ordering::Release);
        }
    }
}

pub struct Shared {
    pub instance_id: i32,
    /// The current plain value of every parameter, as the plugin holds it.
    pub values: Vec<AtomicF32>,
    pub values_generation: AtomicU64,
    /// Bumped when another window writes this instance through its mailbox.
    pub remote_generation: AtomicU64,
    pub mailbox: Mailbox,

    pub pre_l: AnalyzerRing,
    pub pre_r: AnalyzerRing,
    pub post_l: AnalyzerRing,
    pub post_r: AnalyzerRing,
    pub side_l: AnalyzerRing,
    pub side_r: AnalyzerRing,
    pub split_trans_l: AnalyzerRing,
    pub split_trans_r: AnalyzerRing,
    pub split_tonal_l: AnalyzerRing,
    pub split_tonal_r: AnalyzerRing,
    pub split_spectrum_active: AtomicBool,

    pub graph: Seqlock<GraphSnapshot>,
    pub graph_generation: AtomicU64,
    pub last_audio_ms: AtomicU64,

    pub base_sample_rate: AtomicF32,
    pub reported_latency: AtomicI32,
    pub oversampling: AtomicBool,
    pub spectral_active: AtomicBool,
    pub lp_designs: AtomicU64,
    pub design_updates: AtomicU64,

    pub meter_peak: [AtomicF32; 2],
    pub meter_rms: [AtomicF32; 2],
    pub input_peak: [AtomicF32; 2],
    pub input_rms: [AtomicF32; 2],
    pub meter_clipped: AtomicBool,
    pub meter_max_peak: AtomicF32,
    pub input_max_peak: AtomicF32,
    pub nonfinite_recoveries: AtomicI32,
    pub split_transient_meter: AtomicF32,
    pub split_tonal_meter: AtomicF32,
    pub split_ratio_meter: AtomicF32,

    pub dyn_envelope_db: Vec<AtomicF32>,
    pub dyn_gain_db: Vec<AtomicF32>,
    pub dyn_threshold_db: Vec<AtomicF32>,

    pub monitor_mode: AtomicI32,
    pub audition_band: AtomicI32,
    pub detector_audition_band: AtomicI32,
    pub display_tilt: AtomicF32,
    pub spectrum_source: AtomicI32,
    pub lp_omits_dynamics: AtomicBool,
    pub lp_omits_all_pass: AtomicBool,
    pub lp_omits_split: AtomicBool,
    pub other_slot_split: AtomicBool,
    /// Ask the audio thread to rebuild the linear-phase kernel (render settings changed).
    pub force_kernel: AtomicBool,
    pub offline: AtomicBool,
    pub open_views: AtomicI32,

    pub reduction: Arc<ReductionDisplay>,
    pub controller: Mutex<crate::controller::Controller>,
}

impl Shared {
    pub fn new(instance_id: i32, reduction: Arc<ReductionDisplay>) -> Self {
        let f = |v: f32| AtomicF32::new(v);
        Self {
            instance_id,
            values: crate::controller::default_values().into_iter().map(AtomicF32::new).collect(),
            values_generation: AtomicU64::new(0),
            remote_generation: AtomicU64::new(0),
            mailbox: Mailbox::new(),
            pre_l: AnalyzerRing::default(),
            pre_r: AnalyzerRing::default(),
            post_l: AnalyzerRing::default(),
            post_r: AnalyzerRing::default(),
            side_l: AnalyzerRing::default(),
            side_r: AnalyzerRing::default(),
            split_trans_l: AnalyzerRing::default(),
            split_trans_r: AnalyzerRing::default(),
            split_tonal_l: AnalyzerRing::default(),
            split_tonal_r: AnalyzerRing::default(),
            split_spectrum_active: AtomicBool::new(false),
            graph: Seqlock::new(GraphSnapshot::default()),
            graph_generation: AtomicU64::new(0),
            last_audio_ms: AtomicU64::new(0),
            base_sample_rate: f(44100.0),
            reported_latency: AtomicI32::new(0),
            oversampling: AtomicBool::new(false),
            spectral_active: AtomicBool::new(false),
            lp_designs: AtomicU64::new(0),
            design_updates: AtomicU64::new(0),
            meter_peak: [f(0.0), f(0.0)],
            meter_rms: [f(0.0), f(0.0)],
            input_peak: [f(0.0), f(0.0)],
            input_rms: [f(0.0), f(0.0)],
            meter_clipped: AtomicBool::new(false),
            meter_max_peak: f(0.0),
            input_max_peak: f(0.0),
            nonfinite_recoveries: AtomicI32::new(0),
            split_transient_meter: f(0.0),
            split_tonal_meter: f(0.0),
            split_ratio_meter: f(0.5),
            dyn_envelope_db: (0..NUM_BANDS).map(|_| f(-100.0)).collect(),
            dyn_gain_db: (0..NUM_BANDS).map(|_| f(0.0)).collect(),
            dyn_threshold_db: (0..NUM_BANDS).map(|_| f(-24.0)).collect(),
            monitor_mode: AtomicI32::new(0),
            audition_band: AtomicI32::new(-1),
            detector_audition_band: AtomicI32::new(-1),
            display_tilt: f(0.0),
            spectrum_source: AtomicI32::new(0),
            lp_omits_dynamics: AtomicBool::new(false),
            lp_omits_all_pass: AtomicBool::new(false),
            lp_omits_split: AtomicBool::new(false),
            other_slot_split: AtomicBool::new(false),
            force_kernel: AtomicBool::new(false),
            offline: AtomicBool::new(false),
            open_views: AtomicI32::new(0),
            reduction,
            controller: Mutex::new(crate::controller::Controller::default()),
        }
    }

    pub fn value(&self, index: usize) -> f32 {
        self.values.get(index).map(|v| v.load()).unwrap_or(0.0)
    }

    pub fn all_values(&self) -> Vec<f32> {
        self.values.iter().map(|v| v.load()).collect()
    }

    pub fn controller(&self) -> std::sync::MutexGuard<'_, crate::controller::Controller> {
        self.controller.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The editor's graph while no audio runs. Bumps `graph_generation`, so an engine that runs
    /// after all publishes its own snapshot over this one.
    pub fn publish_idle_graph(&self, snap: GraphSnapshot) {
        self.graph.publish(snap);
        self.graph_generation.fetch_add(1, Ordering::Release);
    }

    pub fn clear_meter_clip(&self) {
        self.meter_clipped.store(false, Ordering::Relaxed);
        self.meter_max_peak.store(0.0);
    }
    pub fn clear_input_max(&self) {
        self.input_max_peak.store(0.0);
    }
    pub fn set_monitor_mode(&self, m: i32) {
        self.monitor_mode.store(m.clamp(0, 4), Ordering::Relaxed);
    }
    pub fn set_display_tilt(&self, db: f32) {
        self.display_tilt.store(db.clamp(-12.0, 12.0));
    }
    pub fn set_spectrum_source(&self, s: i32) {
        self.spectrum_source.store(s.clamp(0, 5), Ordering::Relaxed);
    }
    pub fn set_audition(&self, holding: bool, band: i32) {
        self.audition_band.store(if holding && (0..NUM_BANDS as i32).contains(&band) { band } else { -1 }, Ordering::Relaxed);
    }
    pub fn set_detector_audition(&self, holding: bool, band: i32) {
        self.detector_audition_band.store(if holding && (0..NUM_BANDS as i32).contains(&band) { band } else { -1 }, Ordering::Relaxed);
    }
}

pub fn now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}
