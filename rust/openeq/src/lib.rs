//! OpenEQ on OpenPluginSDK: a 32-band parametric, dynamic and linear-phase equalizer with a
//! transient/tonal split and a resonance suppressor. The rules for this code are in AGENTS.md.
//! Ported from the JUCE build in ../../Source, with its identity, parameters and state format.

// The DSP is a line-by-line port that nulls against the JUCE build: its index loops, constants
// written out to the C++ digits and NaN-aware comparisons stay as they are.
#![allow(clippy::needless_range_loop, clippy::excessive_precision, clippy::approx_constant, clippy::neg_cmp_op_on_partial_ord, clippy::too_many_arguments, clippy::enum_variant_names, clippy::should_implement_trait, clippy::collapsible_if)]

pub mod controller;
pub mod dsp;
pub mod editor;
pub mod engine;
pub mod params;
pub mod params_text;
pub mod preset_import;
pub mod preset_tables;
pub mod registry;
pub mod settings;
pub mod shared;
pub mod state;

use crate::dsp::resonance::ResonanceEngine;
use crate::engine::Engine;
use crate::params::{g, PARAMS, PARAM_COUNT};
use crate::shared::Shared;
use openplugin::core::foreign_state::ForeignStateKind;
use openplugin::core::{AuIds, TrackInfo, Vst3Ids};
use openplugin::prelude::*;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const VERSION_LABEL: &str = "1.2.0";

// PR-2: the JUCE build's identity, kept so hosts open old sessions with the port.
static INFO: PluginInfo = PluginInfo::new("com.opengrid.openeq", "OpenEQ", "OpenEQ", "1.2.0", Category::Eq, &PARAMS)
    .with_url("https://github.com/MistaMin/OpenEQ")
    .with_editor(true);

static LAYOUTS: [IoConfig; 4] = [
    IoConfig { input: SpeakerLayout::Stereo, output: SpeakerLayout::Stereo, sidechain: Some(SpeakerLayout::Stereo) },
    IoConfig { input: SpeakerLayout::Mono, output: SpeakerLayout::Mono, sidechain: Some(SpeakerLayout::Stereo) },
    IoConfig { input: SpeakerLayout::Stereo, output: SpeakerLayout::Stereo, sidechain: Some(SpeakerLayout::Mono) },
    IoConfig { input: SpeakerLayout::Mono, output: SpeakerLayout::Mono, sidechain: Some(SpeakerLayout::Mono) },
];

pub struct OpenEQ {
    values: Vec<f32>,
    /// Bumped on every write to `values`, so the engine re-reads them only after a change.
    values_serial: u64,
    shared: Arc<Shared>,
    engine: Box<Engine>,
    /// The engine for the other 2x-oversampling setting, prepared with `engine`, so a switch is a
    /// swap in the block that asks for it (no allocation, latency changes with the parameter).
    spare: Box<Engine>,
    notifier: Option<openplugin::core::HostNotifier>,
    sample_rate: f64,
    max_block: usize,
    channels: usize,
    prepared_oversampling: bool,
}

impl Default for OpenEQ {
    fn default() -> Self {
        let id = registry::next_id();
        let spectral = ResonanceEngine::default();
        let shared = Arc::new(Shared::new(id, spectral.display.clone()));
        registry::add(id, &shared);
        let mut p = Self {
            values: controller::default_values(),
            values_serial: 0,
            engine: Box::new(Engine::new(shared.clone(), spectral)),
            spare: Box::new(Engine::new(shared.clone(), ResonanceEngine::with_display(shared.reduction.clone()))),
            notifier: None,
            shared,
            sample_rate: 0.0,
            max_block: 512,
            channels: 2,
            prepared_oversampling: false,
        };
        // A saved default ("Save as Default") is the starting state of a new instance.
        if let Ok(bytes) = std::fs::read(settings::default_preset_file()) {
            p.apply_state(&bytes);
        }
        p.reset_ab_slots();
        p
    }
}

impl Drop for OpenEQ {
    fn drop(&mut self) {
        registry::remove(self.shared.instance_id);
    }
}

impl OpenEQ {
    fn publish_values(&self) {
        for (i, v) in self.values.iter().enumerate() {
            self.shared.values[i].store(*v);
        }
        self.shared.values_generation.fetch_add(1, Ordering::Release);
    }

    fn reset_ab_slots(&mut self) {
        let mut c = self.shared.controller();
        c.ab_slot = 0;
        c.ab_slots = [Some(self.values.clone()), Some(self.values.clone())];
    }

    /// applyState: false when the bytes are not an OpenEQ state, in which case nothing changed.
    fn apply_state(&mut self, data: &[u8]) -> bool {
        let mut next = self.values.clone();
        let Some(extras) = state::load(data, &mut next) else { return false };
        self.values = next;
        self.values_serial = self.values_serial.wrapping_add(1);
        {
            let mut c = self.shared.controller();
            c.ab_slot = extras.ab_slot;
            c.ab_slots[extras.ab_slot] = Some(self.values.clone());
            c.ab_slots[1 - extras.ab_slot] = Some(extras.ab_other.unwrap_or_else(|| self.values.clone()));
            if let Some(name) = extras.instance_name {
                c.user_name = name.clone();
                registry::set_user_name(self.shared.instance_id, &name);
            }
            self.shared.other_slot_split.store(c.other_slot_split(), Ordering::Relaxed);
        }
        self.shared.set_monitor_mode(0);
        self.shared.set_audition(false, -1);
        self.shared.set_detector_audition(false, -1);
        self.publish_values();
        true
    }

    fn set_value(&mut self, index: usize, value: f32) -> bool {
        if index >= PARAM_COUNT || value.is_nan() {
            return index < PARAM_COUNT;
        }
        let v = controller::snap(index, value);
        self.values[index] = v;
        self.values_serial = self.values_serial.wrapping_add(1);
        self.shared.values[index].store(v);
        true
    }

    fn drain_mailbox(&mut self) {
        let mb = &self.shared.mailbox;
        if !mb.pending.load(Ordering::Acquire) || !mb.pending.swap(false, Ordering::AcqRel) {
            return;
        }
        self.values_serial = self.values_serial.wrapping_add(1);
        for i in 0..PARAM_COUNT {
            if mb.flags[i].swap(false, Ordering::AcqRel) {
                let v = controller::snap(i, mb.values[i].load());
                self.values[i] = v;
                self.shared.values[i].store(v);
            }
        }
    }

    fn after_state_load(&mut self) {
        self.switch_oversampling_if_needed();
        self.engine.relatch(&self.values);
    }

    /// Test hook (examples/golden.rs): hold both engines' kernel workers, so linear-phase designs
    /// land only between blocks and a run does not depend on thread timing.
    #[doc(hidden)]
    pub fn hold_kernel_designs(&self, hold: bool) {
        self.engine.hold_kernel_designs(hold);
        self.spare.hold_kernel_designs(hold);
    }

    #[doc(hidden)]
    pub fn kernel_designs_settled(&self) -> bool {
        self.engine.kernel_designs_settled() && self.spare.kernel_designs_settled()
    }

    /// Both engines at the current rate, `engine` for the wanted oversampling. Allocates.
    fn prepare_engines(&mut self) {
        let os = self.engine.wanted_oversampling(&self.values);
        self.prepared_oversampling = os;
        self.engine.prepare(self.sample_rate, &self.values, os);
        self.spare.prepare(self.sample_rate, &self.values, !os);
        self.shared.reported_latency.store(self.engine.latency() as i32, Ordering::Relaxed);
    }

    /// The kernel quality in use, None in the zero-latency mode, which has no kernel.
    fn linear_phase_quality(&self) -> Option<i32> {
        (self.values[g::PROCESSING_MODE] as i32 != 0).then(|| self.engine.effective_lp_quality(&self.values))
    }

    /// 2x oversampling changes the internal rate: the spare engine, already prepared at the other
    /// rate, takes over. Realtime safe.
    fn switch_oversampling_if_needed(&mut self) {
        if self.sample_rate <= 0.0 || self.engine.wanted_oversampling(&self.values) == self.prepared_oversampling {
            return;
        }
        std::mem::swap(&mut self.engine, &mut self.spare);
        self.prepared_oversampling = !self.prepared_oversampling;
        self.engine.non_realtime = self.spare.non_realtime;
        self.engine.notifier = self.notifier.clone();
        self.spare.notifier = None;
        self.engine.reset();
        self.engine.relatch(&self.values);
    }
}

impl Plugin for OpenEQ {
    fn info(&self) -> &'static PluginInfo {
        &INFO
    }

    fn clap_id(&self) -> Option<&'static str> {
        Some("com.opengrid.openeq")
    }

    fn vst3_ids(&self) -> Option<Vst3Ids> {
        Vst3Ids::from_hex("ABCDEF019182FAEB4F7065714F707131", "ABCDEF011234ABCD4F7065714F707131")
    }

    fn au_ids(&self) -> Option<AuIds> {
        Some(AuIds { subtype: *b"Opq1", manufacturer: *b"Opeq" })
    }

    /// The JUCE build's AAX codes: manufacturer and product from the plugin codes, and the plug-in
    /// ids JUCE makes from 'jcaa' with one letter raised per channel layout (mono b, stereo c).
    fn aax_ids(&self) -> Option<openplugin::core::AaxIds> {
        Some(openplugin::core::AaxIds { manufacturer: *b"Opeq", product: *b"Opq1", mono: *b"jcbb", stereo: *b"jccc" })
    }

    fn lv2_uri(&self) -> Option<&'static str> {
        Some("https://github.com/MistaMin/OpenEQ")
    }

    fn supported_layouts(&self) -> &'static [IoConfig] {
        &LAYOUTS
    }

    fn set_layout(&mut self, layout: IoConfig) -> bool {
        if LAYOUTS.contains(&layout) || LAYOUTS.iter().any(|l| l.input == layout.input && l.output == layout.output && layout.sidechain.is_none()) {
            self.channels = layout.main_channels().clamp(1, 2);
            return true;
        }
        false
    }

    fn prepare(&mut self, sample_rate: f32, max_block: usize, channels: usize) {
        self.sample_rate = if sample_rate > 0.0 { sample_rate as f64 } else { 44100.0 };
        self.max_block = max_block.max(1);
        self.channels = channels.clamp(1, 2);
        self.prepare_engines();
        self.publish_values();
    }

    fn set_offline(&mut self, offline: bool) {
        let quality = self.linear_phase_quality();
        self.engine.non_realtime = offline;
        self.spare.non_realtime = offline;
        self.shared.offline.store(offline, Ordering::Relaxed);
        self.shared.force_kernel.store(true, Ordering::Relaxed);
        self.switch_oversampling_if_needed();
        // Render Quality changes the latency: take it over before the first block of the pass, not
        // with the fade of a change made while playing, which would mute the start of the render.
        if self.linear_phase_quality() != quality {
            self.engine.relatch(&self.values);
            // Offline there is time to wait for the new kernel: the pass does not start flat.
            let asked = Instant::now();
            while offline && !self.engine.kernel_designs_settled() && asked.elapsed() < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn reset(&mut self) {
        self.engine.reset();
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        match PARAMS.iter().position(|p| p.id == id) {
            Some(i) => self.set_value(i, value),
            None => false,
        }
    }

    fn set_param_index(&mut self, index: usize, value: f32) -> bool {
        self.set_value(index, value)
    }

    fn param(&self, id: &str) -> Option<f32> {
        PARAMS.iter().position(|p| p.id == id).map(|i| self.values[i])
    }

    fn process(&mut self, io: &mut [&mut [f32]], frames: usize) {
        self.process_buses(io, None, frames);
    }

    fn process_buses(&mut self, io: &mut [&mut [f32]], sidechain: Option<&[&[f32]]>, frames: usize) {
        let _ftz = openplugin::core::DenormalGuard::new(); // also when a host or test calls process directly
        self.drain_mailbox();
        self.switch_oversampling_if_needed();
        if self.sample_rate <= 0.0 {
            return; // ST-9: before prepare the input passes through
        }
        let chans = io.len().min(2);
        let sc = sidechain.filter(|s| !s.is_empty());
        self.engine.process(&self.values, self.values_serial, &mut io[..chans], sc, frames);
    }

    fn latency(&self) -> usize {
        self.engine.latency()
    }

    fn tail(&self) -> Tail {
        Tail::from_samples(self.engine.tail_samples())
    }

    fn max_latency(&self) -> Option<usize> {
        None
    }

    fn set_host_notifier(&mut self, notifier: openplugin::core::HostNotifier) {
        self.engine.notifier = Some(notifier.clone());
        self.notifier = Some(notifier);
    }

    fn track_info_changed(&mut self, info: &TrackInfo) {
        registry::set_track(self.shared.instance_id, info.name.as_deref().unwrap_or("").trim(), info.colour);
    }

    fn editor_state(&self) -> Option<EditorState> {
        Some(self.shared.clone())
    }

    fn state_is_parameters_only(&self) -> bool {
        false
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        let c = self.shared.controller();
        let other = c.ab_slots[1 - c.ab_slot].clone();
        let extras = state::Extras { ab_slot: c.ab_slot, ab_other: other, instance_name: Some(c.user_name.clone()).filter(|n| !n.is_empty()) };
        drop(c);
        Some(state::save(&self.values, &extras))
    }

    fn load_state(&mut self, data: &[u8]) -> bool {
        let ok = self.apply_state(data);
        if ok {
            self.after_state_load();
        }
        ok
    }

    fn foreign_state_kinds(&self) -> &'static [ForeignStateKind] {
        &[ForeignStateKind::Vst3Component, ForeignStateKind::AuClassInfo, ForeignStateKind::AaxChunk]
    }

    fn load_foreign_state(&mut self, kind: ForeignStateKind, data: &[u8]) -> bool {
        match foreign_chunk(kind, data) {
            Some(chunk) => {
                let ok = self.apply_state(&chunk);
                if ok {
                    self.after_state_load();
                }
                ok
            }
            None => false,
        }
    }
}

/// The JUCE build's own state inside what each format stored around it.
fn foreign_chunk(kind: ForeignStateKind, data: &[u8]) -> Option<Vec<u8>> {
    match kind {
        ForeignStateKind::AuClassInfo => {
            use openplugin::core::foreign_state::plist;
            let root = plist::parse(data).ok()?;
            root.get("jucePluginState").and_then(|v| v.as_data()).map(|d| d.to_vec())
        }
        // VST3 and AAX hold the state bytes first; anything the wrapper appended after the XML is ignored.
        _ => find_juce_state(data).map(|s| s.to_vec()),
    }
}

/// The span of a JUCE binary XML state (magic, length, text) anywhere in `data`.
fn find_juce_state(data: &[u8]) -> Option<&[u8]> {
    let magic = 0x2132_4356u32.to_le_bytes();
    let at = data.windows(4).position(|w| w == magic)?;
    let len = u32::from_le_bytes(data.get(at + 4..at + 8)?.try_into().ok()?) as usize;
    data.get(at..(at + 8 + len).min(data.len()))
}

pub fn make_editor(host: EditorHost) -> Option<Box<dyn Editor>> {
    Some(Box::new(editor::OpenEqEditor::new(host)))
}

openplugin::targets::export_clap!(OpenEQ, editor = make_editor);
openplugin::targets::export_lv2!(OpenEQ, editor = make_editor);
openplugin::targets::export_shell!(OpenEQ, editor = make_editor);
